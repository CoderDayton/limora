use gix::{
    attrs::{StateRef, search::Outcome},
    bstr::BStr,
    filter::plumbing::{
        Pipeline,
        pipeline::{CrlfRoundTripCheck, convert::ToGitOutcome},
    },
    objs::Find,
    worktree::{Stack, stack::state::attributes::Source},
};

pub(crate) struct Attributes {
    stack: Stack,
    diff: Outcome,
}

impl Attributes {
    pub(crate) fn new(repo: &gix::Repository, index: &gix::index::State) -> Option<Attributes> {
        let stack = repo
            .attributes_only(index, Source::WorktreeThenIdMapping)
            .ok()?
            .detach();
        let diff = stack.selected_attribute_matches(["diff"]);
        Some(Attributes { stack, diff })
    }

    pub(crate) fn binary(&mut self, repo: &gix::Repository, path: &BStr) -> Option<bool> {
        let platform = self.stack.at_entry(path, None, &repo.objects).ok()?;
        self.diff.reset();
        platform.matching_attributes(&mut self.diff);
        match self.diff.iter_selected().next()?.assignment.state {
            StateRef::Set => Some(false),
            StateRef::Unset => Some(true),
            _ => None,
        }
    }
}

pub(crate) struct Filters {
    pipeline: Pipeline,
    pub attributes: Attributes,
    index: gix::worktree::Index,
}

impl Filters {
    pub(crate) fn new(repo: &gix::Repository) -> Option<Filters> {
        let index = repo.index_or_empty().ok()?;
        let mut options = gix::filter::Pipeline::options(repo).ok()?;
        options.drivers.clear();
        options.crlf_roundtrip_check = CrlfRoundTripCheck::Skip;
        let pipeline = Pipeline::new(repo.command_context().ok()?, repo.object_hash(), options);
        let attributes = Attributes::new(repo, &index)?;
        Some(Filters {
            pipeline,
            attributes,
            index,
        })
    }

    pub(crate) fn clean(&mut self, repo: &gix::Repository, path: &BStr, data: Vec<u8>) -> Vec<u8> {
        let native = crate::delta::native(path);
        let staged = self.index.entry_by_path(path).map(|entry| entry.id);
        let Ok(platform) = self.attributes.stack.at_entry(path, None, &repo.objects) else {
            return data;
        };
        let converted = match self.pipeline.convert_to_git(
            data.as_slice(),
            &native,
            &mut |_, outcome| {
                platform.matching_attributes(outcome);
            },
            &mut |buf| {
                Ok(staged
                    .and_then(|id| repo.objects.try_find(&id, buf).ok().flatten())
                    .filter(|object| object.kind == gix::object::Kind::Blob)
                    .map(|_| ()))
            },
        ) {
            Ok(ToGitOutcome::Buffer(buffer)) => Some(buffer.to_vec()),
            _ => None,
        };
        converted.unwrap_or(data)
    }
}

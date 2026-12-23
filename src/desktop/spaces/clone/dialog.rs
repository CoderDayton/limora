//! The "Clone from URL" dialog.
use super::{
    Check, Draft,
    jobs::{Job, words},
};
use crate::desktop::{
    github::Access,
    shell::{Dialog, Shell},
    spaces::project::back_link,
    ui::{
        components::{
            Input, glyph, icon_button, key, keyed, label, line, meta, meter, modal_button,
            modal_confirm, modal_note, modal_notice, modal_panel, zpx,
        },
        paths,
        theme::{
            icon, radius, size, space,
            token::{self, Tone},
        },
    },
};
use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use limora_git::clone::{Address, Found, Landing, Refusal, shown};

const WIDTH: f32 = 560.;

/// What the server's answer means for the clone.
fn answer(address: &Address, found: &Found) -> (String, Hsla) {
    let start = match (&found.pull, &found.branch) {
        (Some(number), _) => format!("Opens pull request #{number}"),
        (None, Some(branch)) => format!("Starts on {branch}"),
        (None, None) => "An empty repository".to_owned(),
    };
    let over = if found.url == address.url {
        ""
    } else if found.url.starts_with("https:") {
        " · over HTTPS"
    } else {
        " · over SSH"
    };
    match &found.missing {
        Some(what) => (
            format!("{what} is not there. {start}{over}"),
            Tone::Warn.solid(),
        ),
        None => (format!("{start}{over}"), token::text_secondary()),
    }
}

/// Where the clone will be, once an address says its name.
fn destination(draft: &Draft) -> Option<String> {
    Some(match draft.landing.as_ref()? {
        Landing::Free(folder) => format!("Goes to {}", paths::tilde(folder)),
        Landing::Beside(folder) => format!("Name taken, so it goes to {}", paths::tilde(folder)),
        Landing::Here(folder) => format!("Already cloned in {}", paths::tilde(folder)),
    })
}

fn note_row(mark: impl IntoElement, text: String, tint: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .gap(zpx(space::S6))
        .child(mark)
        .child(meta(text).flex_1().min_w_0().text_color(tint))
}

impl Shell {
    pub(crate) fn clone_dialog(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(draft) = &self.clones.draft else {
            return div().into_any_element();
        };
        let panel = modal_panel("clone", WIDTH)
            .track_focus(&self.dialog_focus)
            .on_key_down(cx.listener(Self::clone_key));
        if let Some(job) = draft.job.and_then(|id| self.clones.job(id)) {
            return self.cloning(panel, job, cx).into_any_element();
        }
        let signing = draft.signing;
        let panel = panel.child(back_link("clone-back").on_click(cx.listener(
            move |this, _, window, cx| {
                if signing {
                    this.sign_for_clone(false, window, cx);
                } else {
                    this.clones.draft = None;
                    this.show_dialog(Dialog::AddSpace, window, cx);
                }
            },
        )));
        if signing {
            return panel.child(self.sign_in_card(cx)).into_any_element();
        }
        let wrong = match &draft.read {
            Err(Refusal::Wrong(why)) => Some(why.clone()),
            _ => None,
        };
        let here = matches!(draft.landing, Some(Landing::Here(_)));
        let others = self.clone_rows(cx);
        panel
            .child(self.dialog_header("Clone from URL", cx))
            .child(modal_note(
                "Enter the Git URL and choose where to clone it. A page's link, owner/name \
                 or a git clone command works too.",
            ))
            .child(label("GIT URL").mt(zpx(space::S4)))
            .child(
                Input::new(&draft.address)
                    .mono()
                    .invalid(wrong.is_some())
                    .on_key_down(cx.listener(Self::clone_key)),
            )
            .children(wrong.map(|why| modal_note(why).text_color(Tone::Danger.solid())))
            .children(self.clone_answer(draft, cx))
            .children(self.offer_list(draft, cx))
            .child(label("PARENT FOLDER").mt(zpx(space::S4)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(zpx(space::S8))
                    .child(
                        div().flex_1().min_w_0().child(
                            Input::new(&draft.folder)
                                .mono()
                                .on_key_down(cx.listener(Self::clone_key)),
                        ),
                    )
                    .child(
                        icon_button("clone-folder", icon::FOLDER)
                            .tooltip("Choose a folder")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.browse_clone_folder(window, cx)
                            })),
                    ),
            )
            .children(destination(draft).map(meta))
            .children(
                draft
                    .error
                    .clone()
                    .map(|error| modal_notice(icon::BRANCH, error)),
            )
            .child(
                modal_confirm(
                    "clone-start",
                    if here { "Open" } else { "Clone" },
                    Tone::Accent,
                    draft.landing.is_some(),
                    cx.listener(|this, _, window, cx| this.start_clone(window, cx)),
                )
                .mt(zpx(space::S4))
                .w_full()
                .justify_center(),
            )
            .when(!others.is_empty(), |panel| {
                panel.child(label("OTHER CLONES")).child(
                    div()
                        .flex()
                        .flex_col()
                        .rounded(zpx(radius::LG))
                        .bg(token::raised())
                        .border(line())
                        .border_color(token::border())
                        .children(others),
                )
            })
            .into_any_element()
    }

    /// The line under the address: what its server says.
    fn clone_answer(&self, draft: &Draft, cx: &mut Context<Self>) -> Option<Div> {
        let address = draft.read.as_ref().ok()?;
        match &draft.check {
            Check::Idle => None,
            Check::Asking => {
                let props = (size::ICON_SMALL, token::text_muted());
                let spinner = self.spinners.get(key("clone-check", 0), props, cx);
                let text = format!("Looking for {}", shown(&address.url));
                Some(note_row(spinner, text, token::text_muted()))
            }
            Check::Found(found) => {
                let (text, tint) = answer(address, found);
                let mark = glyph(icon::PASSED, size::ICON_SMALL, Tone::Ok.solid());
                Some(note_row(mark, text, tint))
            }
            Check::Failed(why) => Some(modal_note(why.clone()).text_color(Tone::Danger.solid())),
        }
    }

    /// The login's repositories that match what is typed, or a way to them.
    fn offer_list(&self, draft: &Draft, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.github.access() == Access::Out {
            return draft.address.read(cx).is_empty().then(|| {
                div()
                    .id("clone-sign-in")
                    .text_size(zpx(size::SMALL))
                    .text_color(token::text_muted())
                    .cursor_pointer()
                    .hover(|link| link.text_color(token::text()))
                    .child("Sign in to GitHub to pick one of your repositories")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.sign_for_clone(true, window, cx)),
                    )
                    .into_any_element()
            });
        }
        let offered = self.clone_offers(cx);
        if offered.is_empty() {
            let coming = self.github.listing() && self.github.repos().is_none();
            return (coming && draft.address.read(cx).is_empty()).then(|| {
                let props = (size::ICON_SMALL, token::text_muted());
                let spinner = self.spinners.get(key("clone-repos", 0), props, cx);
                let text = "Reading your GitHub repositories".to_owned();
                note_row(spinner, text, token::text_muted()).into_any_element()
            });
        }
        let rows = offered.into_iter().enumerate().map(|(at, repo)| {
            let name = repo.name.clone();
            div()
                .id(keyed("clone-offer", &repo.name))
                .px(zpx(space::S10))
                .py(zpx(space::S6))
                .flex()
                .items_center()
                .gap(zpx(space::S8))
                .rounded(zpx(radius::MD))
                .cursor_pointer()
                .when(draft.picked == Some(at), |row| row.bg(token::hover()))
                .hover(|row| row.bg(token::hover()))
                .child(
                    div()
                        .flex_none()
                        .max_w(gpui::relative(0.6))
                        .truncate()
                        .child(SharedString::from(repo.name.clone())),
                )
                .child(meta(repo.about.clone()).flex_1().min_w_0())
                .when(repo.private, |row| row.child(meta("private").flex_none()))
                .on_click(cx.listener(move |this, _, window, cx| this.use_offer(&name, window, cx)))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .children(rows.collect::<Vec<_>>())
                .into_any_element(),
        )
    }

    /// The dialog while the clone it started runs.
    fn cloning(
        &self,
        panel: gpui::Stateful<Div>,
        job: &Job,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let id = job.id;
        panel
            .child(self.dialog_header(format!("Cloning {}", job.name), cx))
            .child(modal_note(format!("Into {}", paths::tilde(&job.folder))))
            .child(meter(job.progress.percent, Tone::Accent.solid()).w_full())
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(meta(words(&job.progress, false)))
                    .child(meta(format!("{:.0}%", job.progress.percent)).flex_none()),
            )
            .child(
                div()
                    .mt(zpx(space::S4))
                    .flex()
                    .justify_end()
                    .gap(zpx(space::S8))
                    .child(
                        modal_button("clone-cancel", "Cancel", None)
                            .on_click(cx.listener(move |this, _, _, _| this.cancel_clone(id))),
                    )
                    .child(
                        modal_button("clone-hide", "Continue in background", None).on_click(
                            cx.listener(|this, _, window, cx| this.close_dialog(window, cx)),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use limora_git::clone::parse;

    #[test]
    fn the_answer_says_where_the_clone_starts() {
        let address = parse("ada/engine").unwrap();
        let mut found = Found {
            url: address.url.clone(),
            branch: Some("main".into()),
            pull: None,
            missing: None,
        };
        assert_eq!(answer(&address, &found).0, "Starts on main");
        found.url = address.twin.clone().unwrap();
        assert_eq!(answer(&address, &found).0, "Starts on main · over SSH");
        found.missing = Some("Branch dev".into());
        assert_eq!(
            answer(&address, &found).0,
            "Branch dev is not there. Starts on main · over SSH"
        );
        found.missing = None;
        found.pull = Some(4);
        assert!(
            answer(&address, &found)
                .0
                .starts_with("Opens pull request #4")
        );
    }
}

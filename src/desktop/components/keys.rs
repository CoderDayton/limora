use gpui::ElementId;
use std::hash::{DefaultHasher, Hash, Hasher};

pub(crate) fn key(name: &str, part: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    part.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn keyed(name: &'static str, part: impl Hash) -> ElementId {
    ElementId::NamedInteger(name.into(), key(name, part))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_tell_names_and_parts_apart() {
        assert_eq!(key("row", "a"), key("row", "a"));
        assert_ne!(key("row", "a"), key("row", "b"));
        assert_ne!(key("row", "a"), key("pane", "a"));
        assert_eq!(keyed("row", "a"), keyed("row", "a"));
    }
}

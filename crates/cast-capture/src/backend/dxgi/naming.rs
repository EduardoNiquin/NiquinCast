//! What Windows calls the displays of a machine and their monitors.

/// What is written in `wide` before the zero that ends it. What comes after
/// that is whatever was in its place before.
pub(super) fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|&unit| unit == 0);
    String::from_utf16_lossy(&wide[..end.unwrap_or(wide.len())])
}

/// The part of the `path` of a monitor that stays the same: which model it
/// is, and where it is plugged in. Windows says all of it as
/// `\\?\DISPLAY#<model>#<where>#{<what kind of thing it is>}`.
pub(super) fn id_in(path: &str) -> Option<String> {
    let mut parts = path.split('#').skip(1);
    let (model, place) = (parts.next()?, parts.next()?);
    Some(format!("{model}#{place}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_ends_at_its_zero_whatever_was_in_its_place_before() {
        let mut name = [0; 32];
        for (unit, letter) in name.iter_mut().zip(r"\\.\DISPLAY1".encode_utf16()) {
            *unit = letter;
        }
        let mut with_a_rest = name;
        with_a_rest[20] = u16::from(b'7');

        assert_eq!(text(&name), r"\\.\DISPLAY1");
        assert_eq!(text(&with_a_rest), text(&name));
        assert_eq!(text(&name[..4]), r"\\.\", "one that has no zero");
    }

    #[test]
    fn a_monitor_is_known_by_its_model_and_where_it_is_plugged_in() {
        let path =
            r"\\?\DISPLAY#ABC1234#5&1a2b3c4d&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

        assert_eq!(id_in(path).as_deref(), Some("ABC1234#5&1a2b3c4d&0&UID4353"));
        for nothing in ["", r"\\.\DISPLAY1", r"\\?\DISPLAY#ABC1234"] {
            assert_eq!(id_in(nothing), None, "{nothing:?}");
        }
    }
}

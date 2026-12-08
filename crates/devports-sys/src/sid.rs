//! Process ownership as the probe compares it: by uid on Unix, by SID string on Windows.
//! Pure, so it is tested on every OS. Anything that does not parse is unknown (fail closed:
//! the stop plan treats an unknown owner as not this user).

/// A SID string (`S-1-<authority>-<sub>...`) in upper case, or `None` when `raw` is not one.
pub(crate) fn parse(raw: &str) -> Option<String> {
    let t = raw.trim();
    let mut parts = t.split('-');
    if !parts.next()?.eq_ignore_ascii_case("s") || parts.next()? != "1" {
        return None;
    }
    let rest: Vec<&str> = parts.collect();
    let numeric = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    (!rest.is_empty() && rest.len() <= 16 && rest.iter().all(numeric))
        .then(|| t.to_ascii_uppercase())
}

/// Whether a process belongs to this user: by uid where both are known (root owns every
/// process for this purpose), else by SID. `None` when ownership cannot be told.
pub(crate) fn owner_is_me(
    uid: Option<u32>,
    user: Option<&str>,
    me_uid: Option<u32>,
    me_user: Option<&str>,
) -> Option<bool> {
    match (uid, me_uid) {
        (Some(a), Some(b)) => Some(a == b || b == 0),
        _ => {
            let (a, b) = (parse(user?)?, parse(me_user?)?);
            Some(a == b)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sid_strings_parse_and_anything_else_is_unknown() {
        assert_eq!(
            parse("S-1-5-21-1004336348-1177238915-682003330-1001"),
            Some("S-1-5-21-1004336348-1177238915-682003330-1001".into())
        );
        assert_eq!(parse(" s-1-5-18\n"), Some("S-1-5-18".into()));
        for bad in [
            "",
            "S-1",
            "S-2-5-18",
            "S-1-5-x",
            "S-1--5",
            "1001",
            "DOMAIN\\me",
            "S-1-5-18-",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn owner_by_uid_then_by_sid() {
        assert_eq!(owner_is_me(Some(501), None, Some(501), None), Some(true));
        assert_eq!(owner_is_me(Some(502), None, Some(501), None), Some(false));
        assert_eq!(owner_is_me(Some(502), None, Some(0), None), Some(true));
        let me = Some("S-1-5-21-1-2-3-1001");
        assert_eq!(owner_is_me(None, me, None, me), Some(true));
        assert_eq!(owner_is_me(None, Some("S-1-5-18"), None, me), Some(false));
        assert_eq!(owner_is_me(None, None, None, me), None);
        assert_eq!(owner_is_me(None, me, None, None), None);
        assert_eq!(owner_is_me(None, Some("junk"), None, me), None);
        assert_eq!(owner_is_me(None, Some("junk"), None, Some("junk")), None);
        let lower = Some("s-1-5-21-1-2-3-1001");
        assert_eq!(owner_is_me(None, lower, None, me), Some(true));
    }
}

//! The rule parser on arbitrary TOML: the three built-in tables and a user rules file merged
//! onto the built-in rules. Errors are fine; panics are not.
#![no_main]

use devports_core::rules::{Rules, RulesFile};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let mut parts = text.splitn(3, '\0');
    let (f, o, p) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let _ = Rules::from_sources(f, o, p);
    if let Ok(user) = toml::from_str::<RulesFile>(&text) {
        let _ = Rules::builtin().merge_user(user);
    }
});

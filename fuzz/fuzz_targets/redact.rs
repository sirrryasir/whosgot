//! The command-line redactor (spec 6.4) on arbitrary argument lists and free text: it must
//! never panic, and it keeps one output word per input word.
#![no_main]

use devports_core::schema::redact;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let args: Vec<String> = text.split('\0').map(String::from).collect();
    let out = redact::command_line(&args);
    assert_eq!(out.len(), args.len());
    let _ = redact::text(&text);
});

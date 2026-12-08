//! `--json` output: schema v1 documents (spec 6) and the error document.

use std::time::SystemTime;

use devports_core::schema::{DocOptions, ErrorBody, ErrorDoc, Header};
use serde::Serialize;

use crate::error::{CliError, code_name};

pub fn print<T: Serialize>(doc: &T) {
    match serde_json::to_string_pretty(doc) {
        Ok(s) => println!("{s}"),
        Err(e) => eprintln!("devports: cannot write JSON: {e}"),
    }
}

pub fn header() -> Header {
    Header::new(SystemTime::now(), &DocOptions::default())
}

pub fn error_doc(e: &CliError) -> ErrorDoc {
    ErrorDoc {
        header: header(),
        error: ErrorBody {
            code: code_name(e.exit).into(),
            message: e.message.clone(),
            exit_code: e.exit,
            hint: e.hint.clone(),
        },
    }
}

/// A document with the standard header and extra keys, for commands the schema has no type for.
pub fn with_header(extra: serde_json::Value) -> serde_json::Value {
    let mut v = serde_json::to_value(header()).unwrap_or_default();
    if let (Some(o), serde_json::Value::Object(x)) = (v.as_object_mut(), extra) {
        o.extend(x);
    }
    v
}

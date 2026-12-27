//! The JSON process contract (version 1), the same shape as `xldif`'s.
//!
//! Every JSON invocation prints one newline-terminated object:
//! `{ok, command, result, warnings, error, metadata}`. `ok` is true exactly
//! when the exit status is 0. `error.code` is a stable category; messages
//! and hints are for people. A failure may carry `error.details`, an object
//! whose keys depend on the code.

use serde::Serialize;
use serde_json::{Value, json};

pub const CONTRACT_VERSION: &str = "1";

#[derive(Debug, Clone, Serialize)]
pub struct Warning {
    pub code: &'static str,
    pub message: String,
    #[serde(skip)]
    pub expiry: Option<xllock::cleanup::ExpiryWarning>,
}

impl From<xllock::Notice> for Warning {
    fn from(n: xllock::Notice) -> Self {
        Self { code: n.code, message: n.message, expiry: None }
    }
}

impl From<xllock::cleanup::ExpiryWarning> for Warning {
    fn from(warning: xllock::cleanup::ExpiryWarning) -> Self {
        Self {
            code: "staging_expiry",
            message: format!(
                "An unpublished Excel edit may be permanently deleted in seven days or later. Copy it outside .xllock to keep it.\n{}",
                warning.path.display()
            ),
            expiry: Some(warning),
        }
    }
}

/// A failed invocation.
#[derive(Debug)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
    pub hint: Option<String>,
    pub details: Option<Box<Value>>,
    usage: bool,
}

impl Failure {
    /// The arguments could not be parsed: exit status 2.
    pub fn usage(message: String, hint: String) -> Self {
        Self { code: "invalid_invocation", message, hint: Some(hint), details: None, usage: true }
    }

    /// A command panicked: a bug in xllock, reported like any other failure.
    pub fn internal(detail: &str) -> Self {
        Self {
            code: "internal_error",
            message: format!("xllock hit an internal error: {detail}"),
            hint: Some("this is a bug in xllock, not a problem with the invocation".to_owned()),
            details: None,
            usage: false,
        }
    }

    pub fn new(code: &'static str, message: String, hint: Option<String>, details: Value, usage: bool) -> Self {
        Self { code, message, hint, details: Some(Box::new(details)), usage }
    }

    pub const fn exit_code(&self) -> u8 {
        if self.usage { 2 } else { 1 }
    }
}

pub struct Envelope(Value);

fn metadata() -> Value {
    json!({"tool": "xllock", "version": crate::VERSION, "contract": CONTRACT_VERSION})
}

impl Envelope {
    pub fn success(command: &str, result: Value, warnings: &[Warning]) -> Self {
        let mut envelope = json!({
            "ok": true,
            "command": command,
            "result": Value::Null,
            "warnings": warnings,
            "error": Value::Null,
            "metadata": metadata(),
        });
        envelope["result"] = result;
        Self(envelope)
    }

    pub fn failure(command: &str, failure: &Failure) -> Self {
        let mut error = json!({"code": failure.code, "message": failure.message});
        if let Some(hint) = &failure.hint {
            error["hint"] = json!(hint);
        }
        if let Some(details) = &failure.details {
            error["details"] = (**details).clone();
        }
        Self(json!({
            "ok": false,
            "command": if command.is_empty() { Value::Null } else { json!(command) },
            "result": Value::Null,
            "warnings": [],
            "error": error,
            "metadata": metadata(),
        }))
    }

    pub fn render(&self, pretty: bool) -> String {
        let mut text = if pretty { serde_json::to_string_pretty(&self.0) } else { serde_json::to_string(&self.0) }
            .expect("JSON values always serialize");
        text.push('\n');
        text
    }
}

use std::fmt::Write;

/// Builds an `/etc/config` file. Output is deterministic: sections and options
/// appear in the exact order they were added, and callers iterate intent in
/// sorted order.
#[derive(Default)]
pub(crate) struct UciFile {
    buf: String,
}

impl UciFile {
    pub(crate) fn new() -> Self {
        Self { buf: String::new() }
    }

    pub(crate) fn comment(&mut self, text: &str) {
        let _ = writeln!(self.buf, "# {}", text);
    }

    pub(crate) fn section(&mut self, typ: &str, name: &str) {
        if !self.buf.is_empty() {
            self.buf.push('\n');
        }
        if name.is_empty() {
            let _ = writeln!(self.buf, "config {}", typ);
        } else {
            let _ = writeln!(self.buf, "config {} '{}'", typ, name);
        }
    }

    pub(crate) fn option(&mut self, key: &str, value: &str) {
        let _ = writeln!(self.buf, "\toption {} {}", key, quote(value));
    }

    pub(crate) fn option_int(&mut self, key: &str, value: i32) {
        self.option(key, &value.to_string());
    }

    pub(crate) fn option_bool(&mut self, key: &str, value: bool) {
        self.option(key, if value { "1" } else { "0" });
    }

    pub(crate) fn list(&mut self, key: &str, value: &str) {
        let _ = writeln!(self.buf, "\tlist {} {}", key, quote(value));
    }

    pub(crate) fn into_bytes(self) -> Vec<u8> {
        self.buf.into_bytes()
    }
}

/// Single-quotes a value for UCI. Passphrases are user data and may contain
/// anything; a single quote inside becomes `'\''` exactly as in shell.
fn quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', r"'\''"))
}

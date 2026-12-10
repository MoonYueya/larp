//! `larp settings`: the layer's settings as a manifest a launcher can
//! build its interface from. It reads `larp_game::settings` only: no
//! game, no GPU, no cache.

use anyhow::Result;
use larp_game::settings::{LauncherSetting, ValueKind, When, launcher_settings};

/// Prints the manifest: JSON with `json`, else a table.
pub fn run(json: bool) -> Result<()> {
    if json {
        print!("{}", manifest_json());
    } else {
        print_table();
    }
    Ok(())
}

/// The manifest as JSON, the form a launcher reads.
pub(crate) fn manifest_json() -> String {
    let mut out = String::with_capacity(24 * 1024);
    out.push_str("{\n");
    out.push_str("  \"schema\": 1,\n");
    out.push_str("  \"generator\": \"larp\",\n");
    out.push_str("  \"version\": ");
    out.push_str(&json_str(env!("CARGO_PKG_VERSION")));
    out.push_str(",\n  \"settings\": [\n");
    for (i, s) in launcher_settings().iter().enumerate() {
        if i > 0 {
            out.push_str(",\n");
        }
        out.push_str(&entry_json(s));
    }
    out.push_str("\n  ]\n}\n");
    out
}

fn entry_json(s: &LauncherSetting) -> String {
    let mut out = String::with_capacity(512);
    out.push_str("    {\n");
    out.push_str(&line("key", &json_str(s.key), true));
    out.push_str(&line("env", &json_str(s.env), true));
    out.push_str(&line("kind", &json_str(s.kind.as_str()), true));
    out.push_str(&line("page", &json_str(s.page), true));
    out.push_str(&line("label", &json_str(s.label), true));
    out.push_str(&line("about", &json_str(s.about), true));
    out.push_str(&line("default", &json_str(s.default), true));
    out.push_str(&line("unit", &json_str(s.unit), true));

    out.push_str("      \"choices\": [");
    if s.choices.is_empty() {
        out.push(']');
    } else {
        out.push('\n');
        for (i, c) in s.choices.iter().enumerate() {
            out.push_str("        {\"value\": ");
            out.push_str(&json_str(c.value));
            out.push_str(", \"label\": ");
            out.push_str(&json_str(c.label));
            out.push('}');
            if i + 1 < s.choices.len() {
                out.push(',');
            }
            out.push('\n');
        }
        out.push_str("      ]");
    }
    out.push_str(",\n");

    out.push_str(&line("min", &number(s.min), true));
    out.push_str(&line("max", &number(s.max), true));
    out.push_str(&line("step", &number(s.step), true));
    let on = if s.kind == ValueKind::Bool {
        json_str(s.on)
    } else {
        "null".to_owned()
    };
    let off = if s.kind == ValueKind::Bool {
        json_str(s.off)
    } else {
        "null".to_owned()
    };
    out.push_str(&line("on", &on, true));
    out.push_str(&line("off", &off, true));
    out.push_str(&line("when", &when(s.when), false));
    out.push_str("    }");
    out
}

/// One `"name": value` line of an entry (with its comma, or without on the
/// entry's last field).
fn line(name: &str, value: &str, comma: bool) -> String {
    format!(
        "      \"{name}\": {value}{}\n",
        if comma { "," } else { "" }
    )
}

fn number(v: Option<f64>) -> String {
    v.map(|v| format!("{v}"))
        .unwrap_or_else(|| "null".to_owned())
}

fn when(when: Option<When>) -> String {
    match when {
        None => "null".to_owned(),
        Some(When::Now) => json_str("now"),
        Some(When::Reset) => json_str("reset"),
        Some(When::Start(_)) => json_str("start"),
    }
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn print_table() {
    println!(
        "{:<18} {:<7} {:<12} {:<12} {}",
        "env", "kind", "page", "default", "about"
    );
    for s in launcher_settings() {
        let default = if s.default.is_empty() {
            "(unset)"
        } else {
            s.default
        };
        println!(
            "{:<18} {:<7} {:<12} {:<12} {}",
            s.env,
            s.kind.as_str(),
            s.page,
            default,
            s.about
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{json_str, manifest_json};
    use larp_game::settings::{ValueKind, launcher_settings};

    /// The JSON this command prints, parsed by a reader of the subset it
    /// emits: the test that the manifest is valid JSON.
    #[derive(Debug, PartialEq)]
    enum Value {
        Null,
        Bool(bool),
        Num(f64),
        Str(String),
        Arr(Vec<Value>),
        Obj(Vec<(String, Value)>),
    }

    struct Parser {
        chars: Vec<char>,
        i: usize,
    }

    impl Parser {
        fn new(s: &str) -> Self {
            Parser {
                chars: s.chars().collect(),
                i: 0,
            }
        }

        fn peek(&self) -> Option<char> {
            self.chars.get(self.i).copied()
        }

        fn ws(&mut self) {
            while self.peek().is_some_and(|c| c.is_whitespace()) {
                self.i += 1;
            }
        }

        fn expect(&mut self, c: char) {
            assert_eq!(self.peek(), Some(c), "expected {c} at {}", self.i);
            self.i += 1;
        }

        fn value(&mut self) -> Value {
            self.ws();
            match self.peek() {
                Some('{') => self.object(),
                Some('[') => self.array(),
                Some('"') => Value::Str(self.string()),
                Some('t') => {
                    self.literal("true");
                    Value::Bool(true)
                }
                Some('f') => {
                    self.literal("false");
                    Value::Bool(false)
                }
                Some('n') => {
                    self.literal("null");
                    Value::Null
                }
                Some(_) => self.number(),
                None => panic!("end of JSON"),
            }
        }

        fn object(&mut self) -> Value {
            self.expect('{');
            let mut fields = Vec::new();
            self.ws();
            if self.peek() == Some('}') {
                self.i += 1;
                return Value::Obj(fields);
            }
            loop {
                self.ws();
                let key = self.string();
                self.ws();
                self.expect(':');
                fields.push((key, self.value()));
                self.ws();
                match self.peek() {
                    Some(',') => self.i += 1,
                    Some('}') => {
                        self.i += 1;
                        return Value::Obj(fields);
                    }
                    other => panic!("object: {other:?}"),
                }
            }
        }

        fn array(&mut self) -> Value {
            self.expect('[');
            let mut items = Vec::new();
            self.ws();
            if self.peek() == Some(']') {
                self.i += 1;
                return Value::Arr(items);
            }
            loop {
                items.push(self.value());
                self.ws();
                match self.peek() {
                    Some(',') => self.i += 1,
                    Some(']') => {
                        self.i += 1;
                        return Value::Arr(items);
                    }
                    other => panic!("array: {other:?}"),
                }
            }
        }

        fn string(&mut self) -> String {
            self.expect('"');
            let mut out = String::new();
            loop {
                let c = self.chars[self.i];
                self.i += 1;
                match c {
                    '"' => return out,
                    '\\' => {
                        let e = self.chars[self.i];
                        self.i += 1;
                        match e {
                            '"' => out.push('"'),
                            '\\' => out.push('\\'),
                            'n' => out.push('\n'),
                            'r' => out.push('\r'),
                            't' => out.push('\t'),
                            'u' => {
                                let hex: String = self.chars[self.i..self.i + 4].iter().collect();
                                let n = u32::from_str_radix(&hex, 16).unwrap();
                                out.push(char::from_u32(n).unwrap());
                                self.i += 4;
                            }
                            other => panic!("escape {other:?}"),
                        }
                    }
                    c if (c as u32) < 0x20 => panic!("control character {c:?} in a string"),
                    c => out.push(c),
                }
            }
        }

        fn number(&mut self) -> Value {
            let start = self.i;
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
            {
                self.i += 1;
            }
            let text: String = self.chars[start..self.i].iter().collect();
            Value::Num(text.parse().unwrap_or_else(|_| panic!("number {text:?}")))
        }

        fn literal(&mut self, text: &str) {
            for c in text.chars() {
                self.expect(c);
            }
        }
    }

    fn parse(s: &str) -> Value {
        let mut p = Parser::new(s);
        let v = p.value();
        p.ws();
        assert_eq!(p.i, p.chars.len(), "trailing bytes");
        v
    }

    fn field<'a>(fields: &'a [(String, Value)], name: &str) -> &'a Value {
        &fields
            .iter()
            .find(|(k, _)| k == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .1
    }

    #[test]
    fn the_manifest_parses_and_describes_every_setting() {
        let root = parse(&manifest_json());
        let Value::Obj(fields) = &root else {
            panic!("not an object")
        };
        assert_eq!(field(fields, "schema"), &Value::Num(1.0));
        assert_eq!(field(fields, "generator"), &Value::Str("larp".into()));
        let Value::Arr(settings) = field(fields, "settings") else {
            panic!("settings is no array")
        };
        assert_eq!(settings.len(), launcher_settings().len());

        for item in settings {
            let Value::Obj(f) = item else {
                panic!("a setting is no object")
            };
            for name in [
                "key", "env", "kind", "page", "label", "about", "default", "unit",
            ] {
                assert!(
                    matches!(field(f, name), Value::Str(_)),
                    "{name} is no string"
                );
            }
            let Value::Str(key) = field(f, "key") else {
                unreachable!()
            };
            let Value::Str(env) = field(f, "env") else {
                unreachable!()
            };
            assert!(!key.is_empty() && !env.is_empty());
            let Value::Str(kind) = field(f, "kind") else {
                unreachable!()
            };
            assert!(
                ["bool", "int", "float", "choice", "string"].contains(&kind.as_str()),
                "{key}: kind {kind}"
            );
            assert!(
                matches!(field(f, "choices"), Value::Arr(_)),
                "{key}: choices"
            );
            for name in ["min", "max", "step", "when"] {
                assert!(
                    matches!(field(f, name), Value::Null | Value::Num(_) | Value::Str(_)),
                    "{key}: {name}"
                );
            }
            for name in ["on", "off"] {
                assert!(
                    matches!(field(f, name), Value::Null | Value::Str(_)),
                    "{key}: {name}"
                );
            }
        }
    }

    #[test]
    fn strings_escape_the_manifest_grammar() {
        assert_eq!(json_str("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
        assert_eq!(parse(&json_str("x\u{1}y")), Value::Str("x\u{1}y".into()));
    }

    #[test]
    fn a_boolean_entry_carries_its_two_values_and_a_list_entry_does_not() {
        let Value::Obj(fields) = parse(&manifest_json()) else {
            panic!()
        };
        let Value::Arr(settings) = field(&fields, "settings") else {
            panic!()
        };
        let Value::Obj(first) = &settings[0] else {
            panic!()
        };
        assert_eq!(
            field(first, "kind"),
            &Value::Str(ValueKind::Choice.as_str().into())
        );
        assert_eq!(field(first, "on"), &Value::Null);
        let Value::Obj(last) = settings.last().unwrap() else {
            panic!()
        };
        assert_eq!(
            field(last, "kind"),
            &Value::Str(ValueKind::Bool.as_str().into())
        );
        assert!(matches!(field(last, "on"), Value::Str(_)));
    }
}

/// Strip JSONC line comments (`//`), block comments (`/* */`), and trailing commas
/// outside of string literals so standard `serde_json` can parse `tsconfig.json`.
pub(super) fn strip_jsonc(input: &str) -> String {
    let mut cleaner = JsoncCleaner::new(input);
    cleaner.strip_comments();
    cleaner.strip_trailing_commas();
    cleaner.finish()
}

struct JsoncCleaner {
    text: String,
}

impl JsoncCleaner {
    fn new(input: &str) -> Self {
        Self {
            text: input.strip_prefix('\u{FEFF}').unwrap_or(input).to_string(),
        }
    }

    fn strip_comments(&mut self) {
        let input = self.text.as_str();
        let bytes = input.as_bytes();
        let mut out = String::with_capacity(input.len());
        let mut i = 0;
        let mut in_string = false;

        while i < bytes.len() {
            let ch = input[i..].chars().next().unwrap_or('\0');
            let ch_len = ch.len_utf8();

            if in_string {
                out.push(ch);
                i += ch_len;
                if ch == '\\' && i < bytes.len() {
                    let next = input[i..].chars().next().unwrap_or('\0');
                    out.push(next);
                    i += next.len_utf8();
                } else if ch == '"' {
                    in_string = false;
                }
                continue;
            }

            if ch == '"' {
                in_string = true;
                out.push(ch);
                i += ch_len;
            } else if bytes[i..].starts_with(b"//") {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            } else if bytes[i..].starts_with(b"/*") {
                i += 2;
                let mut had_newline = false;
                while i + 1 < bytes.len() && !bytes[i..].starts_with(b"*/") {
                    if bytes[i] == b'\n' {
                        out.push('\n');
                        had_newline = true;
                    }
                    i += 1;
                }
                if !had_newline {
                    out.push(' ');
                }
                if i + 1 < bytes.len() {
                    i += 2;
                } else {
                    i = bytes.len();
                }
            } else {
                out.push(ch);
                i += ch_len;
            }
        }

        self.text = out;
    }

    fn strip_trailing_commas(&mut self) {
        let input = self.text.as_str();
        let bytes = input.as_bytes();
        let mut out = String::with_capacity(input.len());
        let mut i = 0;
        let mut in_string = false;

        while i < bytes.len() {
            let ch = input[i..].chars().next().unwrap_or('\0');
            let ch_len = ch.len_utf8();

            if in_string {
                out.push(ch);
                i += ch_len;
                if ch == '\\' && i < bytes.len() {
                    let next = input[i..].chars().next().unwrap_or('\0');
                    out.push(next);
                    i += next.len_utf8();
                } else if ch == '"' {
                    in_string = false;
                }
                continue;
            }

            if ch == '"' {
                in_string = true;
                out.push(ch);
                i += ch_len;
            } else if ch == ',' {
                let mut look = i + 1;
                while look < bytes.len() && bytes[look].is_ascii_whitespace() {
                    look += 1;
                }
                if look < bytes.len() && matches!(bytes[look], b'}' | b']') {
                    i += 1;
                } else {
                    out.push(',');
                    i += 1;
                }
            } else {
                out.push(ch);
                i += ch_len;
            }
        }

        self.text = out;
    }

    fn finish(self) -> String {
        self.text
    }
}

#[cfg(test)]
mod tests {
    use super::strip_jsonc;

    #[test]
    fn preserves_comment_tokens_inside_strings_and_strips_comments_and_trailing_commas() {
        let raw = "\u{FEFF}{
            // line comment
            \"compilerOptions\": {
                /* block comment */
                \"paths\": {
                    \"@/*\": [\"./generated/*\", \"./src/*\",],
                    \"url\": [\"https://example.com/*\"],
                },
            },
        }";
        let cleaned = strip_jsonc(raw);
        let parsed: serde_json::Value = serde_json::from_str(&cleaned).expect("valid JSON");
        assert_eq!(parsed["compilerOptions"]["paths"]["@/*"][1], "./src/*");
        assert_eq!(
            parsed["compilerOptions"]["paths"]["url"][0],
            "https://example.com/*"
        );
    }
}

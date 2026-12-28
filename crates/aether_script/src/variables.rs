//! Finds the global variables of a script.

use std::collections::BTreeMap;

/// The names of all `let` and `const` outside functions and blocks, with the text of what they
/// are set to.
pub(crate) fn declarations(code: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    // The code without comments, cut into statements at the outer level.
    let mut statement = String::new();
    let mut depth = 0u32;
    let mut chars = code.chars().peekable();
    let mut finish = |statement: &mut String| {
        let text = statement.trim();
        let rest = text.strip_prefix("let ").or_else(|| text.strip_prefix("const "));
        if let Some((name, value)) = rest.and_then(|r| r.split_once('=')) {
            found.insert(name.trim().to_owned(), value.trim().to_owned());
        } else if let Some(name) = rest {
            found.insert(name.trim().to_owned(), String::new());
        }
        statement.clear();
    };
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                chars.by_ref().find(|&c| c == '\n');
                statement.push('\n');
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut level = 1;
                let mut last = ' ';
                while level > 0
                    && let Some(c) = chars.next()
                {
                    match (last, c) {
                        ('*', '/') => level -= 1,
                        ('/', '*') => level += 1,
                        _ => {
                            last = c;
                            continue;
                        }
                    }
                    last = ' ';
                }
            }
            '"' | '`' | '\'' => {
                statement.push(c);
                while let Some(inner) = chars.next() {
                    statement.push(inner);
                    if inner == '\\' && c != '`' {
                        statement.extend(chars.next());
                    } else if inner == c {
                        break;
                    }
                }
            }
            '{' | '(' | '[' => {
                depth += 1;
                statement.push(c);
            }
            '}' | ')' | ']' => {
                depth = depth.saturating_sub(1);
                statement.push(c);
                // Functions end without a semicolon.
                if c == '}'
                    && depth == 0
                    && !statement.trim_start().starts_with("let ")
                    && !statement.trim_start().starts_with("const ")
                {
                    statement.clear();
                }
            }
            ';' if depth == 0 => finish(&mut statement),
            _ => statement.push(c),
        }
    }
    finish(&mut statement);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_variables_are_found_with_their_text() {
        let code = r#"
            // let hidden = 1;
            let speed = 4.0; /* let also /* nested */ = 2; */ let up = vec3(0, 1, 0);
            const NAME = "a; let b = {";
            fn on_start() { let inner = 5; }
            let settings = #{ a: 1, b: [1, 2] };
            let nothing;
            fn other() { `text ${1}` }
            let last = -1
        "#;
        let found = declarations(code);
        let expected = [
            ("speed", "4.0"),
            ("up", "vec3(0, 1, 0)"),
            ("NAME", r#""a; let b = {""#),
            ("settings", "#{ a: 1, b: [1, 2] }"),
            ("nothing", ""),
            ("last", "-1"),
        ];
        assert_eq!(found, expected.map(|(a, b)| (a.to_owned(), b.to_owned())).into());
    }
}

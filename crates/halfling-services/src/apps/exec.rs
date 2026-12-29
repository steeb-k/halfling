//! The `Exec` key: splitting it into arguments and expanding its field codes.
//! Nothing here, or after it, goes through a shell: what is in a value stays in
//! the argument it is in.

use std::fmt;

/// The most arguments, and bytes in all, a command may come to.
const MOST_ARGUMENTS: usize = 256;
const MOST_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecError {
    /// There is no program in it.
    Empty,
    /// A quote that is never closed, or a `\` with nothing after it.
    Unterminated,
    /// A `%` code the specification does not have.
    FieldCode(Option<char>),
    /// A program name with `=` in it, which the specification forbids.
    Program,
    /// A NUL, or longer than any real command.
    Unusable,
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("there is no program to run"),
            Self::Unterminated => f.write_str("its command line has an unfinished quote"),
            Self::FieldCode(Some(c)) => write!(f, "its command line has the unknown code %{c}"),
            Self::FieldCode(None) => f.write_str("its command line ends in a lone %"),
            Self::Program => f.write_str("its program name has a \"=\" in it"),
            Self::Unusable => f.write_str("its command line cannot be used"),
        }
    }
}

impl std::error::Error for ExecError {}

/// Splits a command line into arguments.
///
/// Lines that follow the specification (reserved characters only inside double
/// quotes, where `\` escapes `"`, `` ` ``, `$` and `\`) are read exactly as it
/// says. Lines that break it, with single quotes or a bare `\`, are read as
/// desktops conventionally do, which is as a shell quotes words, but with no
/// expansion of any kind.
pub fn split(line: &str) -> Result<Vec<String>, ExecError> {
    let mut arguments = Vec::new();
    let mut argument = String::new();
    // Quotes make an argument even if nothing is between them.
    let mut started = false;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' | '\n' => {
                if started {
                    arguments.push(std::mem::take(&mut argument));
                    started = false;
                }
                continue;
            }
            '"' => loop {
                match chars.next().ok_or(ExecError::Unterminated)? {
                    '"' => break,
                    '\\' => match chars.next().ok_or(ExecError::Unterminated)? {
                        escaped @ ('"' | '`' | '$' | '\\') => argument.push(escaped),
                        other => argument.extend(['\\', other]),
                    },
                    other => argument.push(other),
                }
            },
            '\'' => loop {
                match chars.next().ok_or(ExecError::Unterminated)? {
                    '\'' => break,
                    other => argument.push(other),
                }
            },
            '\\' => argument.push(chars.next().ok_or(ExecError::Unterminated)?),
            other => argument.push(other),
        }
        started = true;
    }
    if started {
        arguments.push(argument);
    }
    Ok(arguments)
}

/// What field codes stand for.
#[derive(Debug, Clone, Copy, Default)]
pub struct Fields<'a> {
    /// `%c`: the translated name.
    pub name: &'a str,
    /// `%i`: the icon.
    pub icon: Option<&'a str>,
    /// `%k`: the desktop file.
    pub file: &'a str,
}

/// The arguments of an `Exec` value when no files or URLs are given.
pub fn expand(line: &str, fields: Fields<'_>) -> Result<Vec<String>, ExecError> {
    let mut command = Vec::new();
    for argument in split(line)? {
        if argument == "%i" {
            if let Some(icon) = fields.icon.filter(|icon| !icon.is_empty()) {
                command.extend(["--icon".to_owned(), icon.to_owned()]);
            }
            continue;
        }
        let mut expanded = String::new();
        let mut removed = false;
        let mut chars = argument.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                expanded.push(c);
                continue;
            }
            match chars.next() {
                Some('%') => expanded.push('%'),
                Some('c') => expanded.push_str(fields.name),
                Some('k') => expanded.push_str(fields.file),
                // Files and URLs, of which there are none; the deprecated
                // codes; and an icon that is not an argument of its own.
                Some('f' | 'F' | 'u' | 'U' | 'd' | 'D' | 'n' | 'N' | 'v' | 'm' | 'i') => {
                    removed = true;
                }
                other => return Err(ExecError::FieldCode(other)),
            }
        }
        if !(removed && expanded.is_empty()) {
            command.push(expanded);
        }
    }
    check(&command)?;
    Ok(command)
}

/// What any command must satisfy.
pub fn check(command: &[String]) -> Result<(), ExecError> {
    let program = command.first().ok_or(ExecError::Empty)?;
    if program.is_empty() {
        return Err(ExecError::Empty);
    }
    if program.contains('=') {
        return Err(ExecError::Program);
    }
    let bytes: usize = command.iter().map(String::len).sum();
    if command.len() > MOST_ARGUMENTS
        || bytes > MOST_BYTES
        || command.iter().any(|argument| argument.contains('\0'))
    {
        return Err(ExecError::Unusable);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIELDS: Fields<'static> = Fields {
        name: "My App",
        icon: Some("my-icon"),
        file: "/apps/my.desktop",
    };

    fn run(line: &str) -> Vec<String> {
        expand(line, FIELDS).unwrap_or_else(|error| panic!("{line}: {error}"))
    }

    #[test]
    fn arguments_are_split_and_unquoted() {
        assert_eq!(run("app  -a\t--b=c "), ["app", "-a", "--b=c"]);
        assert_eq!(
            run(r#""/opt/My App/run" "a b" "q\"\`\$\\" "" x"y z"w"#),
            ["/opt/My App/run", "a b", "q\"`$\\", "", "xy zw"]
        );
        // Only those four are escapes inside double quotes.
        assert_eq!(run(r#"app "C:\dir\n""#), ["app", r"C:\dir\n"]);
    }

    #[test]
    fn field_codes_are_expanded_without_files() {
        assert_eq!(run("app %f %F %u %U %d %D %n %N %v %m"), ["app"]);
        assert_eq!(run("app --url=%u end"), ["app", "--url=", "end"]);
        assert_eq!(run("app %i"), ["app", "--icon", "my-icon"]);
        assert_eq!(
            run("app --name %c %k"),
            ["app", "--name", "My App", "/apps/my.desktop"]
        );
        assert_eq!(run("app 100%% %%f"), ["app", "100%", "%f"]);
        assert_eq!(run(r#"app "%U""#), ["app"]);
        let bare = Fields {
            icon: None,
            ..FIELDS
        };
        assert_eq!(expand("app %i", bare).unwrap(), ["app"]);
    }

    #[test]
    fn hostile_values_stay_arguments() {
        assert_eq!(
            run(r#"app ; rm -rf ~ && $(reboot) `id` | cat > /x"#),
            [
                "app",
                ";",
                "rm",
                "-rf",
                "~",
                "&&",
                "$(reboot)",
                "`id`",
                "|",
                "cat",
                ">",
                "/x"
            ]
        );
        // Values are put in after splitting, so they cannot add arguments.
        let hostile = Fields {
            name: "a b\"; rm -rf / %f",
            icon: Some("--exec=sh -c x"),
            file: "/a dir/$(x).desktop",
        };
        assert_eq!(
            expand("app %c %i %k", hostile).unwrap(),
            [
                "app",
                "a b\"; rm -rf / %f",
                "--icon",
                "--exec=sh -c x",
                "/a dir/$(x).desktop"
            ]
        );
        assert_eq!(
            run("sh -c 'echo \"$HOME\"'"),
            ["sh", "-c", "echo \"$HOME\""]
        );
    }

    #[test]
    fn broken_lines_are_refused() {
        for (line, error) in [
            ("", ExecError::Empty),
            ("   ", ExecError::Empty),
            ("%f", ExecError::Empty),
            ("\"\" x", ExecError::Empty),
            ("app \"open", ExecError::Unterminated),
            ("app 'open", ExecError::Unterminated),
            ("app \\", ExecError::Unterminated),
            ("app %x", ExecError::FieldCode(Some('x'))),
            ("app %", ExecError::FieldCode(None)),
            ("A=1 app", ExecError::Program),
            ("app a\0b", ExecError::Unusable),
        ] {
            assert_eq!(expand(line, FIELDS), Err(error), "{line:?}");
        }
        let long = format!("app{}", " x".repeat(MOST_ARGUMENTS));
        assert_eq!(expand(&long, FIELDS), Err(ExecError::Unusable));
    }
}

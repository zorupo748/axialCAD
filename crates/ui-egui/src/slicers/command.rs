//! Shell-like word splitting without invoking a shell.

use std::fmt;

const MAX_LINE_BYTES: usize = 4096;
const MAX_WORDS: usize = 64;
const FILE_PLACEHOLDER: &str = "{file}";

/// Why a custom launch command cannot be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandError {
    Empty,
    UnterminatedQuote,
    MissingFile,
    FileInProgram,
    LineTooLong,
    TooManyWords,
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::Empty => "the command is empty",
            Self::UnterminatedQuote => "the command contains an unterminated quote",
            Self::MissingFile => "the command does not contain {file}",
            Self::FileInProgram => "the program word cannot contain {file}",
            Self::LineTooLong => "the command is longer than 4096 bytes",
            Self::TooManyWords => "the command contains more than 64 words",
        };
        f.write_str(message)
    }
}

impl std::error::Error for CommandError {}

fn push_word(words: &mut Vec<String>, word: &mut String, started: &mut bool) -> Result<(), CommandError> {
    if !*started {
        return Ok(());
    }
    if words.len() >= MAX_WORDS {
        return Err(CommandError::TooManyWords);
    }
    words.push(std::mem::take(word));
    *started = false;
    Ok(())
}

/// Split a custom command into an executable and arguments, then substitute `{file}` once per word.
///
/// Only spaces and tabs separate words outside quotes. No shell expansion or command execution is
/// performed; in particular, semicolons, pipes, dollar signs and backticks are ordinary characters.
pub fn custom_argv(line: &str, file: &str) -> Result<Vec<String>, CommandError> {
    if line.len() > MAX_LINE_BYTES {
        return Err(CommandError::LineTooLong);
    }

    let mut words = Vec::new();
    let mut word = String::new();
    let mut started = false;
    let mut quote = None;
    let mut chars = line.chars();

    while let Some(ch) = chars.next() {
        match quote {
            Some('"') => match ch {
                '"' => quote = None,
                '\\' => {
                    if let Some(next) = chars.next() {
                        if next == '"' || next == '\\' {
                            word.push(next);
                        } else {
                            word.push('\\');
                            word.push(next);
                        }
                    } else {
                        word.push('\\');
                    }
                }
                _ => word.push(ch),
            },
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    word.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    started = true;
                }
                ' ' | '\t' => push_word(&mut words, &mut word, &mut started)?,
                '\\' => {
                    started = true;
                    if let Some(next) = chars.next() {
                        word.push(next);
                    } else {
                        word.push('\\');
                    }
                }
                _ => {
                    word.push(ch);
                    started = true;
                }
            },
            Some(_) => return Err(CommandError::UnterminatedQuote),
        }
    }

    if quote.is_some() {
        return Err(CommandError::UnterminatedQuote);
    }
    push_word(&mut words, &mut word, &mut started)?;
    if words.is_empty() {
        return Err(CommandError::Empty);
    }

    let Some(program) = words.first() else {
        return Err(CommandError::Empty);
    };
    if program.contains(FILE_PLACEHOLDER) {
        return Err(CommandError::FileInProgram);
    }
    if program.is_empty() {
        return Err(CommandError::Empty);
    }
    if !words.iter().any(|word| word.contains(FILE_PLACEHOLDER)) {
        return Err(CommandError::MissingFile);
    }

    // `replace` does not scan the replacement text, so a file name containing `{file}` is literal.
    Ok(words.into_iter().map(|word| word.replace(FILE_PLACEHOLDER, file)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quotes_escapes_and_shell_metacharacters_without_a_shell() {
        let line = r#"slicer	"two words" 'three words' outside\ space "quote:\"" "slash:\\" --file={file} ; | $ `"#;
        let file = "a b.3mf";
        let expected = vec![
            "slicer".to_string(),
            "two words".to_string(),
            "three words".to_string(),
            "outside space".to_string(),
            "quote:\"".to_string(),
            "slash:\\".to_string(),
            format!("--file={file}"),
            ";".to_string(),
            "|".to_string(),
            "$".to_string(),
            "`".to_string(),
        ];
        assert_eq!(custom_argv(line, file), Ok(expected));
    }

    #[test]
    fn keeps_empty_quoted_arguments() {
        assert_eq!(custom_argv(r#"slicer "" {file}"#, "x.3mf"), Ok(vec!["slicer".to_string(), String::new(), "x.3mf".to_string()]));
    }

    #[test]
    fn substitutes_after_splitting_and_never_recurses_into_the_file_name() {
        let file = "a \"b\"; rm -rf ~ {file}.3mf";
        let expected = vec!["slicer".to_string(), format!("--input={file}"), file.to_string()];
        assert_eq!(custom_argv(r#"slicer --input={file} {file}"#, file), Ok(expected));
    }

    #[test]
    fn reports_each_command_error() {
        assert_eq!(custom_argv(" \t ", "x"), Err(CommandError::Empty));
        assert_eq!(custom_argv("\"\" {file}", "x"), Err(CommandError::Empty));
        assert_eq!(custom_argv(r#"slicer "unterminated {file}"#, "x"), Err(CommandError::UnterminatedQuote));
        assert_eq!(custom_argv("slicer 'unterminated {file}", "x"), Err(CommandError::UnterminatedQuote));
        assert_eq!(custom_argv("slicer --input", "x"), Err(CommandError::MissingFile));
        assert_eq!(custom_argv(r#""{file}" --input"#, "x"), Err(CommandError::FileInProgram));

        let too_long = format!("{} {{file}}", "x".repeat(MAX_LINE_BYTES));
        assert_eq!(custom_argv(&too_long, "x"), Err(CommandError::LineTooLong));
    }

    #[test]
    fn enforces_the_word_limit_at_its_boundary() {
        let mut line = String::from("slicer {file}");
        for _ in 0..(MAX_WORDS - 2) {
            line.push_str(" x");
        }
        assert!(custom_argv(&line, "x").is_ok());
        line.push_str(" x");
        assert_eq!(custom_argv(&line, "x"), Err(CommandError::TooManyWords));
    }

    #[test]
    fn display_describes_the_error() {
        assert_eq!(CommandError::MissingFile.to_string(), "the command does not contain {file}");
    }
}

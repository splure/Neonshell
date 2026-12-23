//! Turns source text into a list of pipelines. Words keep their unexpanded parts so
//! variables and globs are resolved only when the command actually runs.

use std::collections::BTreeMap;

pub type Aliases = BTreeMap<String, String>;

#[derive(Debug, PartialEq)]
pub enum ParseError {
    /// More input could make this valid: an open quote or a trailing `|`, `&&`, `||`.
    Incomplete(&'static str),
    Syntax(String),
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Incomplete(msg) => f.write_str(msg),
            Self::Syntax(msg) => f.write_str(msg),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Bare(String),
    Quoted(String),
    Var { name: String, quoted: bool },
}

pub type Word = Vec<Part>;

#[derive(Debug, Clone, PartialEq)]
pub enum Redirect {
    Read(Word),
    Write { fd: u8, target: Word, append: bool },
    Dup { fd: u8, to: u8 },
}

#[derive(Debug, Default, PartialEq)]
pub struct Command {
    pub words: Vec<Word>,
    pub redirects: Vec<Redirect>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Connector {
    Always,
    IfOk,
    IfFailed,
}

pub type Pipeline = Vec<Command>;
pub type List = Vec<(Connector, Pipeline)>;

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Word(Word),
    Pipe,
    And,
    Or,
    Semi,
    Newline,
    Read,
    Write { fd: u8, append: bool },
    Dup { fd: u8, to: u8 },
}

impl Token {
    fn starts_command(&self) -> bool {
        matches!(self, Self::Pipe | Self::And | Self::Or | Self::Semi | Self::Newline)
    }
}

pub fn parse(src: &str, aliases: &Aliases) -> Result<List, ParseError> {
    let tokens = expand_aliases(lex(src)?, aliases, &mut Vec::new())?;
    let mut list = List::new();
    let mut pipeline = Pipeline::new();
    let mut command = Command::default();
    let mut connector = Connector::Always;
    let mut dangling = false;
    let mut tokens = tokens.into_iter();

    while let Some(token) = tokens.next() {
        let empty = command == Command::default();
        match token {
            Token::Word(word) => command.words.push(word),
            Token::Dup { fd, to } => command.redirects.push(Redirect::Dup { fd, to }),
            Token::Read | Token::Write { .. } => {
                let Some(Token::Word(target)) = tokens.next() else {
                    return Err(ParseError::Syntax("expected a file name after redirect".into()));
                };
                command.redirects.push(match token {
                    Token::Write { fd, append } => Redirect::Write { fd, target, append },
                    _ => Redirect::Read(target),
                });
            }
            Token::Newline if empty => continue,
            _ if empty => return Err(ParseError::Syntax("missing command before operator".into())),
            Token::Pipe => {
                pipeline.push(std::mem::take(&mut command));
                dangling = true;
                continue;
            }
            Token::And | Token::Or | Token::Semi | Token::Newline => {
                pipeline.push(std::mem::take(&mut command));
                list.push((connector, std::mem::take(&mut pipeline)));
                connector = match token {
                    Token::And => Connector::IfOk,
                    Token::Or => Connector::IfFailed,
                    _ => Connector::Always,
                };
                dangling = connector != Connector::Always;
                continue;
            }
        }
        dangling = false;
    }

    if dangling {
        return Err(ParseError::Incomplete("expected a command after operator"));
    }
    if command != Command::default() {
        pipeline.push(command);
        list.push((connector, pipeline));
    }
    Ok(list)
}

fn expand_aliases(
    tokens: Vec<Token>,
    aliases: &Aliases,
    active: &mut Vec<String>,
) -> Result<Vec<Token>, ParseError> {
    let mut out = Vec::with_capacity(tokens.len());
    let mut at_start = true;
    for token in tokens {
        if at_start
            && let Token::Word(word) = &token
            && let [Part::Bare(name)] = word.as_slice()
            && let Some(value) = aliases.get(name)
            && !active.contains(name)
        {
            active.push(name.clone());
            out.extend(expand_aliases(lex(value)?, aliases, active)?);
            active.pop();
            at_start = false;
            continue;
        }
        at_start = token.starts_command();
        out.push(token);
    }
    Ok(out)
}

fn lex(src: &str) -> Result<Vec<Token>, ParseError> {
    let chars: Vec<char> = src.chars().collect();
    let at = |i: usize| chars.get(i).copied();
    let mut tokens = Vec::new();
    let mut i = 0;

    while let Some(c) = at(i) {
        let next = at(i + 1);
        let (token, len) = match c {
            '\n' => (Token::Newline, 1),
            c if c.is_whitespace() => {
                i += 1;
                continue;
            }
            '#' => {
                while at(i).is_some_and(|c| c != '\n') {
                    i += 1;
                }
                continue;
            }
            '|' if next == Some('|') => (Token::Or, 2),
            '|' => (Token::Pipe, 1),
            '&' if next == Some('&') => (Token::And, 2),
            '&' => {
                return Err(ParseError::Syntax(
                    "background jobs are not supported (quote '&' to use it literally)".into(),
                ));
            }
            ';' => (Token::Semi, 1),
            '<' => (Token::Read, 1),
            '>' => lex_output_redirect(&chars, i, 1)?,
            '1' | '2' if next == Some('>') => {
                let (token, len) = lex_output_redirect(&chars, i + 1, c as u8 - b'0')?;
                (token, len + 1)
            }
            _ => {
                let (word, end) = lex_word(&chars, i)?;
                (Token::Word(word), end - i)
            }
        };
        tokens.push(token);
        i += len;
    }
    Ok(tokens)
}

/// `i` points at `>`. Returns the token and its length from there.
fn lex_output_redirect(chars: &[char], i: usize, fd: u8) -> Result<(Token, usize), ParseError> {
    match (chars.get(i + 1), chars.get(i + 2)) {
        (Some('>'), _) => Ok((Token::Write { fd, append: true }, 2)),
        (Some('&'), Some('1')) => Ok((Token::Dup { fd, to: 1 }, 3)),
        (Some('&'), Some('2')) => Ok((Token::Dup { fd, to: 2 }, 3)),
        (Some('&'), _) => Err(ParseError::Syntax("expected 1 or 2 after '>&'".into())),
        _ => Ok((Token::Write { fd, append: false }, 1)),
    }
}

fn lex_word(chars: &[char], mut i: usize) -> Result<(Word, usize), ParseError> {
    let mut word = Word::new();
    let mut bare = String::new();
    let flush = |bare: &mut String, word: &mut Word| {
        if !bare.is_empty() {
            word.push(Part::Bare(std::mem::take(bare)));
        }
    };

    while let Some(&c) = chars.get(i) {
        match c {
            c if c.is_whitespace() || "|&;<>".contains(c) => break,
            '\'' => {
                flush(&mut bare, &mut word);
                let len = chars[i + 1..]
                    .iter()
                    .position(|&c| c == '\'')
                    .ok_or(ParseError::Incomplete("unclosed single quote"))?;
                word.push(Part::Quoted(chars[i + 1..i + 1 + len].iter().collect()));
                i += len + 2;
            }
            '"' => {
                flush(&mut bare, &mut word);
                i += 1;
                let mut text = String::new();
                loop {
                    match chars.get(i) {
                        None => return Err(ParseError::Incomplete("unclosed double quote")),
                        Some('"') => break,
                        Some('$') => match lex_var(chars, i)? {
                            Some((name, end)) => {
                                word.push(Part::Quoted(std::mem::take(&mut text)));
                                word.push(Part::Var { name, quoted: true });
                                i = end;
                            }
                            None => {
                                text.push('$');
                                i += 1;
                            }
                        },
                        Some(&c) => {
                            text.push(c);
                            i += 1;
                        }
                    }
                }
                word.push(Part::Quoted(text));
                i += 1;
            }
            '$' => match lex_var(chars, i)? {
                Some((name, end)) => {
                    flush(&mut bare, &mut word);
                    word.push(Part::Var { name, quoted: false });
                    i = end;
                }
                None => {
                    bare.push('$');
                    i += 1;
                }
            },
            c => {
                bare.push(c);
                i += 1;
            }
        }
    }
    flush(&mut bare, &mut word);
    Ok((word, i))
}

/// `i` points at `$`. Returns the variable name and the index after it, or None for a literal `$`.
fn lex_var(chars: &[char], i: usize) -> Result<Option<(String, usize)>, ParseError> {
    let rest = &chars[i + 1..];
    match rest.first() {
        Some('?') => Ok(Some(("?".into(), i + 2))),
        Some('(') => Err(ParseError::Syntax(
            "command substitution is not supported (single-quote '$(' to use it literally)".into(),
        )),
        Some('{') => {
            let len = rest
                .iter()
                .position(|&c| c == '}')
                .ok_or_else(|| ParseError::Syntax("unclosed '${'".into()))?;
            Ok(Some((rest[1..len].iter().collect(), i + 2 + len)))
        }
        Some(c) if c.is_ascii_alphabetic() || *c == '_' => {
            let name: String =
                rest.iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').collect();
            let end = i + 1 + name.len();
            Ok(Some((name, end)))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(src: &str) -> List {
        parse(src, &Aliases::new()).unwrap()
    }

    fn bare(s: &str) -> Word {
        vec![Part::Bare(s.into())]
    }

    #[test]
    fn backslashes_are_literal() {
        assert_eq!(ok(r"cd C:\Users\me\")[0].1[0].words[1], bare(r"C:\Users\me\"));
    }

    #[test]
    fn connectors_and_pipes() {
        let list = ok("a | b && c || d; e");
        let connectors: Vec<_> = list.iter().map(|(c, _)| *c).collect();
        use Connector::*;
        assert_eq!(connectors, [Always, IfOk, IfFailed, Always]);
        assert_eq!(list[0].1.len(), 2);
    }

    #[test]
    fn redirects() {
        let list = ok("a >out 2>&1 <in");
        assert_eq!(
            list[0].1[0].redirects,
            [
                Redirect::Write { fd: 1, target: bare("out"), append: false },
                Redirect::Dup { fd: 2, to: 1 },
                Redirect::Read(bare("in")),
            ]
        );
    }

    #[test]
    fn digits_inside_words_are_not_redirects() {
        let list = ok("echo v2>f");
        assert_eq!(list[0].1[0].words[1], bare("v2"));
    }

    #[test]
    fn incomplete_versus_syntax_errors() {
        let err = |s| parse(s, &Aliases::new()).unwrap_err();
        for src in ["echo 'a", "echo \"a", "a |", "a &&\n"] {
            assert!(matches!(err(src), ParseError::Incomplete(_)), "{src}");
        }
        for src in ["| a", "a ;; b", "a >", "a &", "echo $(b)"] {
            assert!(matches!(err(src), ParseError::Syntax(_)), "{src}");
        }
    }

    #[test]
    fn aliases_expand_once_and_only_in_command_position() {
        let aliases = Aliases::from([("ls".into(), "ls -a".into()), ("x".into(), "ls | y".into())]);
        assert_eq!(parse("x ls", &aliases).unwrap(), ok("ls -a | y ls"));
    }
}

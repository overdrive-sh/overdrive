//! A lexical reader for the part of a Quint file the derives need.
//!
//! It strips comments, then reads, inside `module <name> { ... }` blocks, the declarations
//! `action <name>[(<params>)]`, `def <name>(<params>)` and `val <name>` / `pure val <name>`
//! together with their bodies, and the imports `import <module>[(<args>)].* from "<path>"`. It
//! is not a Quint parser: a construct it cannot read is refused
//! with a message, never guessed.

/// Words that start a declaration at module level; the body of the declaration before one ends
/// at it.
const DECLARATION_KEYWORDS: [&str; 13] = [
    "action", "def", "val", "pure", "type", "import", "export", "const", "var", "assume", "run",
    "temporal", "module",
];

/// What a declaration declares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Action,
    Def,
    Val,
}

impl Kind {
    const fn keyword(self) -> &'static str {
        match self {
            Self::Action => "action",
            Self::Def => "def",
            Self::Val => "val",
        }
    }
}

/// One declaration of a module.
#[derive(Clone, Debug)]
pub struct Decl {
    pub kind: Kind,
    pub name: String,
    /// The parameter names, in order.
    pub params: Vec<String>,
    /// The text after `:` and before `=`, when there is one.
    pub annotation: Option<String>,
    /// The text after `=`, comments stripped, trimmed.
    pub body: String,
    /// Whether the text after `=` spans lines (a newline before the body's first or between its
    /// last characters), which the wrapper check refuses rather than guesses.
    pub multiline: bool,
}

impl Decl {
    /// The value of a `val` or `pure val` whose body is an integer literal (an `: int`
    /// annotation is allowed).
    pub fn integer(&self) -> Option<u64> {
        let annotated_int = self.annotation.as_deref().is_none_or(|text| text == "int");
        let digits = !self.body.is_empty() && self.body.bytes().all(|byte| byte.is_ascii_digit());
        if self.kind == Kind::Val && annotated_int && digits {
            self.body.parse().ok()
        } else {
            None
        }
    }
}

/// One `import <module>[(<args>)].* from "<path>"` of a module; `path` is the text between the
/// quotes. Imports of any other shape are not read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Import {
    pub module: String,
    pub path: String,
}

/// What is wrong with the `t_<Name>` wrapper of an owner action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WrapperFault {
    Missing,
    Arity { wrapper: usize, owner: usize },
    MultiLine,
    Body,
}

/// One `module <name> { ... }` block.
#[derive(Clone, Debug)]
pub struct Module {
    pub name: String,
    decls: Vec<Decl>,
    imports: Vec<Import>,
}

impl Module {
    /// The declaration of `name` of the given kind.
    pub fn find(&self, kind: Kind, name: &str) -> Option<&Decl> {
        self.decls.iter().find(|decl| decl.kind == kind && decl.name == name)
    }

    /// The imports of module `module` this module declares, in order.
    pub fn imports_of<'a>(&'a self, module: &'a str) -> impl Iterator<Item = &'a Import> {
        self.imports.iter().filter(move |import| import.module == module)
    }

    /// The actions this module declares.
    pub fn actions(&self) -> impl Iterator<Item = &Decl> {
        self.decls.iter().filter(|decl| decl.kind == Kind::Action)
    }

    /// Whether this (trace) module wraps the owner action `action` as `t_<Name>`: declared with
    /// the action's parameter count, on one line, whose body is exactly the call of the action on
    /// the wrapper's own parameters in order.
    pub fn wrapper_fault(&self, action: &Decl) -> Option<WrapperFault> {
        let Some(wrapper) = self.find(Kind::Action, &format!("t_{}", action.name)) else {
            return Some(WrapperFault::Missing);
        };
        if wrapper.params.len() != action.params.len() {
            return Some(WrapperFault::Arity {
                wrapper: wrapper.params.len(),
                owner: action.params.len(),
            });
        }
        if wrapper.multiline {
            return Some(WrapperFault::MultiLine);
        }
        let call = if wrapper.params.is_empty() {
            action.name.clone()
        } else {
            format!("{}({})", action.name, wrapper.params.join(","))
        };
        let body: String = wrapper.body.chars().filter(|c| !c.is_whitespace()).collect();
        (body != call).then_some(WrapperFault::Body)
    }
}

/// The modules of one Quint file.
#[derive(Clone, Debug)]
pub struct Spec {
    modules: Vec<Module>,
}

impl Spec {
    /// Read `text`; the error names what the reader could not read.
    pub fn read(text: &str) -> Result<Self, String> {
        let stripped = strip_comments(text)?;
        let tokens = tokenize(&stripped)?;
        let mut modules = Vec::new();
        let mut at = 0;
        while let Some(token) = tokens.get(at) {
            if token.depth != 0 || token.kind != TokenKind::Word || token.text != "module" {
                at += 1;
                continue;
            }
            let (module, resume) = read_module(&stripped, &tokens, at)?;
            modules.push(module);
            at = resume;
        }
        Ok(Self { modules })
    }

    /// The module called `name`.
    pub fn module(&self, name: &str) -> Option<&Module> {
        self.modules.iter().find(|module| module.name == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    Word,
    Symbol,
    Text,
}

/// One token; `depth` is the bracket nesting of the token (a bracket has the depth of its own
/// pair's surroundings).
#[derive(Clone, Copy, Debug)]
struct Token<'a> {
    kind: TokenKind,
    text: &'a str,
    start: usize,
    end: usize,
    depth: usize,
}

impl Token<'_> {
    fn is_word(&self, word: &str) -> bool {
        self.kind == TokenKind::Word && self.text == word
    }

    fn is_symbol(&self, symbol: &str) -> bool {
        self.kind == TokenKind::Symbol && self.text == symbol
    }

    fn starts_declaration(&self) -> bool {
        self.depth == 0 && self.kind == TokenKind::Word && DECLARATION_KEYWORDS.contains(&self.text)
    }
}

/// Replace every comment by one space (newlines inside a block comment are kept); strings are
/// copied as they are.
fn strip_comments(text: &str) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('"', _) => copy_string(&mut chars, &mut out)?,
            ('/', Some('/')) => {
                while chars.next_if(|next| *next != '\n').is_some() {}
                out.push(' ');
            }
            ('/', Some('*')) => {
                chars.next();
                skip_block_comment(&mut chars, &mut out)?;
            }
            _ => out.push(c),
        }
    }
    Ok(out)
}

fn copy_string(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> Result<(), String> {
    out.push('"');
    while let Some(c) = chars.next() {
        out.push(c);
        match c {
            '\\' => out.extend(chars.next()),
            '"' => return Ok(()),
            _ => {}
        }
    }
    Err("a string literal is not terminated".to_owned())
}

fn skip_block_comment(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    out: &mut String,
) -> Result<(), String> {
    out.push(' ');
    while let Some(c) = chars.next() {
        match c {
            '*' if chars.next_if_eq(&'/').is_some() => return Ok(()),
            '\n' => out.push('\n'),
            _ => {}
        }
    }
    Err("a block comment is not terminated".to_owned())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '\''
}

const fn closes(open: char, close: char) -> bool {
    matches!((open, close), ('(', ')') | ('[', ']') | ('{', '}'))
}

fn tokenize(text: &str) -> Result<Vec<Token<'_>>, String> {
    let mut tokens = Vec::new();
    let mut open: Vec<char> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((start, c)) = chars.next() {
        let depth = open.len();
        let (kind, end) = if c.is_whitespace() {
            continue;
        } else if c == '"' {
            (TokenKind::Text, string_end(&mut chars)?)
        } else if is_word_char(c) {
            let mut end = start + c.len_utf8();
            while let Some((at, next)) = chars.next_if(|(_, next)| is_word_char(*next)) {
                end = at + next.len_utf8();
            }
            (TokenKind::Word, end)
        } else {
            (TokenKind::Symbol, start + c.len_utf8())
        };
        let depth = match c {
            '(' | '[' | '{' => {
                open.push(c);
                depth
            }
            ')' | ']' | '}' => match open.pop() {
                Some(opener) if closes(opener, c) => open.len(),
                _ => return Err(format!("`{c}` closes nothing that was opened")),
            },
            _ => depth,
        };
        tokens.push(Token { kind, text: &text[start..end], start, end, depth });
    }
    if open.is_empty() { Ok(tokens) } else { Err("a bracket is not closed".to_owned()) }
}

/// The end of the string whose opening quote was just consumed.
fn string_end(chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>) -> Result<usize, String> {
    while let Some((at, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            '"' => return Ok(at + 1),
            _ => {}
        }
    }
    Err("a string literal is not terminated".to_owned())
}

/// Read the `module <name> { ... }` that starts at token `at`; returns it and the index after it.
fn read_module(text: &str, tokens: &[Token<'_>], at: usize) -> Result<(Module, usize), String> {
    let name = tokens.get(at + 1).filter(|token| token.kind == TokenKind::Word);
    let open = tokens.get(at + 2).filter(|token| token.is_symbol("{"));
    let (Some(name), Some(open)) = (name, open) else {
        return Err("`module` is not followed by a name and `{`".to_owned());
    };
    let close = tokens
        .iter()
        .enumerate()
        .skip(at + 3)
        .find(|(_, token)| token.depth == 0 && token.is_symbol("}"));
    let Some((close_at, close)) = close else {
        return Err(format!("module `{}` is not closed", name.text));
    };
    let body = &text[open.end..close.start];
    let (decls, imports) = read_members(body)?;
    Ok((Module { name: name.text.to_owned(), decls, imports }, close_at + 1))
}

fn read_members(body: &str) -> Result<(Vec<Decl>, Vec<Import>), String> {
    let tokens = tokenize(body)?;
    let mut decls = Vec::new();
    let mut imports = Vec::new();
    let mut at = 0;
    while at < tokens.len() {
        if let Some(import) = read_import(&tokens, at) {
            imports.push(import);
        }
        let Some((kind, name_at)) = declaration_head(&tokens, at) else {
            at += 1;
            continue;
        };
        let (decl, resume) = read_declaration(body, &tokens, kind, name_at)?;
        decls.push(decl);
        at = resume;
    }
    Ok((decls, imports))
}

/// The import whose `import` keyword is token `at`, when it has the shape
/// `import <module>[(<args>)].* from "<path>"`.
fn read_import(tokens: &[Token<'_>], at: usize) -> Option<Import> {
    if !tokens.get(at).is_some_and(|token| token.depth == 0 && token.is_word("import")) {
        return None;
    }
    let module = tokens.get(at + 1).filter(|token| token.kind == TokenKind::Word)?;
    let mut next = at + 2;
    if tokens.get(next).is_some_and(|token| token.depth == 0 && token.is_symbol("(")) {
        let close = tokens
            .iter()
            .enumerate()
            .skip(next + 1)
            .find(|(_, token)| token.depth == 0 && token.is_symbol(")"))?;
        next = close.0 + 1;
    }
    let shape = tokens.get(next..next + 4)?;
    let path = shape[3].text.strip_prefix('"').and_then(|text| text.strip_suffix('"'));
    let reads = shape[0].is_symbol(".") && shape[1].is_symbol("*") && shape[2].is_word("from");
    (reads && shape[3].kind == TokenKind::Text)
        .then_some(path)
        .flatten()
        .map(|path| Import { module: module.text.to_owned(), path: path.to_owned() })
}

/// The kind of the declaration starting at token `at` and the index of its name token.
fn declaration_head(tokens: &[Token<'_>], at: usize) -> Option<(Kind, usize)> {
    let token = tokens.get(at).filter(|token| token.depth == 0)?;
    let following = tokens.get(at + 1);
    match token.text {
        "action" if token.kind == TokenKind::Word => Some((Kind::Action, at + 1)),
        "def" if token.kind == TokenKind::Word => Some((Kind::Def, at + 1)),
        "val" if token.kind == TokenKind::Word => Some((Kind::Val, at + 1)),
        "pure" if token.kind == TokenKind::Word => match following {
            Some(next) if next.is_word("val") => Some((Kind::Val, at + 2)),
            Some(next) if next.is_word("def") => Some((Kind::Def, at + 2)),
            _ => None,
        },
        _ => None,
    }
}

/// Read the declaration whose name token is `at`; returns it and the index of the token that
/// ends its body.
fn read_declaration(
    body: &str,
    tokens: &[Token<'_>],
    kind: Kind,
    at: usize,
) -> Result<(Decl, usize), String> {
    let keyword = kind.keyword();
    let Some(name) = tokens.get(at).filter(|t| t.depth == 0 && t.kind == TokenKind::Word) else {
        return Err(format!("a `{keyword}` declaration has no name"));
    };
    let (params, after_params) = read_params(tokens, at + 1, name.text)?;
    let Some(equals) = find_assignment(body, tokens, after_params) else {
        return Err(format!("`{keyword} {}` has no `=` body", name.text));
    };
    let annotation = read_annotation(body, tokens, after_params, equals, name.text)?;
    let ends = tokens
        .iter()
        .enumerate()
        .skip(equals + 1)
        .find(|(_, token)| token.starts_declaration())
        .map(|(index, _)| index);
    let body_start = tokens[equals].end;
    let body_end = ends.and_then(|index| tokens.get(index)).map_or(body.len(), |token| token.start);
    let decl = Decl {
        kind,
        name: name.text.to_owned(),
        params,
        annotation,
        body: body[body_start..body_end].trim().to_owned(),
        multiline: body[body_start..body_end].trim_end().contains('\n'),
    };
    Ok((decl, ends.unwrap_or(tokens.len())))
}

/// The parameter names of the list starting at token `at`, and the index after the list.
fn read_params(
    tokens: &[Token<'_>],
    at: usize,
    owner: &str,
) -> Result<(Vec<String>, usize), String> {
    if !tokens.get(at).is_some_and(|token| token.depth == 0 && token.is_symbol("(")) {
        return Ok((Vec::new(), at));
    }
    let close = tokens
        .iter()
        .enumerate()
        .skip(at + 1)
        .find(|(_, token)| token.depth == 0 && token.is_symbol(")"))
        .map(|(index, _)| index)
        .ok_or_else(|| format!("the parameter list of `{owner}` is not closed"))?;
    let mut params = Vec::new();
    let mut segment_start = at + 1;
    for index in at + 1..=close {
        let token = &tokens[index];
        let ends_segment = index == close || (token.depth == 1 && token.is_symbol(","));
        if !ends_segment {
            continue;
        }
        if let Some(first) = tokens.get(segment_start).filter(|_| segment_start < index) {
            if first.kind != TokenKind::Word {
                return Err(format!("a parameter of `{owner}` does not start with a name"));
            }
            params.push(first.text.to_owned());
        }
        segment_start = index + 1;
    }
    Ok((params, close + 1))
}

/// The index of the `=` that starts the body of the declaration whose header ends at `from`.
fn find_assignment(body: &str, tokens: &[Token<'_>], from: usize) -> Option<usize> {
    let bytes = body.as_bytes();
    for (index, token) in tokens.iter().enumerate().skip(from) {
        if token.starts_declaration() {
            return None;
        }
        let before = token.start.checked_sub(1).and_then(|at| bytes.get(at));
        let after = bytes.get(token.end);
        let plain = !before.is_some_and(|byte| b"=<>!".contains(byte))
            && !after.is_some_and(|byte| b"=>".contains(byte));
        if token.depth == 0 && token.is_symbol("=") && plain {
            return Some(index);
        }
    }
    None
}

fn read_annotation(
    body: &str,
    tokens: &[Token<'_>],
    from: usize,
    equals: usize,
    name: &str,
) -> Result<Option<String>, String> {
    if from == equals {
        return Ok(None);
    }
    let colon = &tokens[from];
    if !colon.is_symbol(":") {
        return Err(format!(
            "`{name}` has text between its name and `=` that is not a type annotation"
        ));
    }
    Ok(Some(body[colon.end..tokens[equals].start].trim().to_owned()))
}

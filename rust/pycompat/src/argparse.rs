//! `argparse` as CPython 3.11 parses a command line and words its help and errors: the parts a
//! program's parsers use (store, store_const, store_true/false, append, append_const, count, help,
//! version, BooleanOptionalAction; nargs ?, *, +, N, ...; int, float or a named type; choices;
//! groups and mutually exclusive groups; abbreviated long options; HelpFormatter and
//! RawDescriptionHelpFormatter). Parsing gives the namespace or how the program exits (help and
//! version on stdout, errors on stderr with the usage, as `parser.error` writes them).

use indexmap::IndexMap;

use crate::value::Py;

#[derive(Clone, Debug, PartialEq)]
pub enum Nargs {
    /// `None`: one value.
    One,
    /// `'?'`
    Optional,
    /// `'*'`
    ZeroOrMore,
    /// `'+'`
    OneOrMore,
    /// `argparse.REMAINDER` (`'...'`)
    Remainder,
    Exactly(usize),
    /// nargs=0 (the actions that take no value)
    Zero,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Store,
    StoreConst,
    StoreTrue,
    StoreFalse,
    Append,
    AppendConst,
    Count,
    Help,
    Version(String),
    BooleanOptional,
}

/// What a value is converted with: `str`, `int`, `float`, or a function by its `__name__`
/// (Err: a ValueError, TypeError or ArgumentTypeError's message).
#[derive(Clone)]
pub enum Type {
    Str,
    Int,
    Float,
    Named(&'static str, fn(&str) -> Result<Py, TypeFailure>),
}

/// A type function's failure: `invalid <type> value: 'x'`, or an ArgumentTypeError's own words.
#[derive(Clone, Debug)]
pub enum TypeFailure {
    Invalid,
    Message(String),
}

/// A default, or `argparse.SUPPRESS` (nothing in the namespace).
#[derive(Clone, Debug, PartialEq)]
pub enum Default {
    Value(Py),
    Suppress,
}

#[derive(Clone)]
pub struct Arg {
    pub option_strings: Vec<String>,
    pub dest: String,
    pub nargs: Nargs,
    pub konst: Py,
    pub default: Default,
    pub typ: Type,
    pub choices: Option<Vec<Py>>,
    pub required: bool,
    /// None: no help; Some(None): SUPPRESS; Some(Some(text)).
    pub help: Option<Option<String>>,
    pub metavar: Option<String>,
    pub kind: Kind,
}

impl Arg {
    fn suppressed(&self) -> bool {
        matches!(self.help, Some(None))
    }

    fn help_text(&self) -> Option<&str> {
        match &self.help {
            Some(Some(t)) => Some(t),
            _ => None,
        }
    }

    fn takes_nothing(&self) -> bool {
        self.nargs == Nargs::Zero
    }
}

/// `add_argument`'s keyword arguments.
#[derive(Clone)]
pub struct Opts {
    pub kind: Kind,
    pub nargs: Option<Nargs>,
    pub konst: Py,
    pub default: Option<Default>,
    pub typ: Type,
    pub choices: Option<Vec<Py>>,
    pub required: Option<bool>,
    pub help: Option<Option<String>>,
    pub metavar: Option<String>,
    pub dest: Option<String>,
}

impl std::default::Default for Opts {
    fn default() -> Opts {
        Opts {
            kind: Kind::Store,
            nargs: None,
            konst: Py::None,
            default: None,
            typ: Type::Str,
            choices: None,
            required: None,
            help: None,
            metavar: None,
            dest: None,
        }
    }
}

impl Opts {
    pub fn new() -> Opts {
        <Opts as std::default::Default>::default()
    }

    pub fn help(mut self, text: &str) -> Opts {
        self.help = Some(Some(text.to_string()));
        self
    }
    pub fn suppress_help(mut self) -> Opts {
        self.help = Some(None);
        self
    }
    pub fn kind(mut self, k: Kind) -> Opts {
        self.kind = k;
        self
    }
    pub fn nargs(mut self, n: Nargs) -> Opts {
        self.nargs = Some(n);
        self
    }
    pub fn konst(mut self, v: Py) -> Opts {
        self.konst = v;
        self
    }
    pub fn default_value(mut self, v: Py) -> Opts {
        self.default = Some(Default::Value(v));
        self
    }
    pub fn suppress_default(mut self) -> Opts {
        self.default = Some(Default::Suppress);
        self
    }
    pub fn typ(mut self, t: Type) -> Opts {
        self.typ = t;
        self
    }
    pub fn choices(mut self, c: Vec<Py>) -> Opts {
        self.choices = Some(c);
        self
    }
    pub fn str_choices(mut self, c: &[&str]) -> Opts {
        self.choices = Some(c.iter().map(|x| Py::Str((*x).to_string())).collect());
        self
    }
    pub fn required(mut self, r: bool) -> Opts {
        self.required = Some(r);
        self
    }
    pub fn metavar(mut self, m: &str) -> Opts {
        self.metavar = Some(m.to_string());
        self
    }
    pub fn dest(mut self, d: &str) -> Opts {
        self.dest = Some(d.to_string());
        self
    }
}

pub struct Group {
    pub title: Option<String>,
    pub description: Option<String>,
    actions: Vec<usize>,
}

pub struct MutexGroup {
    pub required: bool,
    actions: Vec<usize>,
}

/// Where an argument goes: the parser's own groups, a group made with add_argument_group, or a
/// mutually exclusive group (and the group it's in).
#[derive(Clone, Copy)]
pub enum Into {
    Parser,
    Group(usize),
    Mutex(usize, Option<usize>),
}

pub struct Parser {
    pub prog: String,
    pub usage: Option<String>,
    pub description: Option<String>,
    pub epilog: Option<String>,
    /// RawDescriptionHelpFormatter (description and epilog kept as written).
    pub raw: bool,
    pub allow_abbrev: bool,
    actions: Vec<Arg>,
    groups: Vec<Group>,
    mutex: Vec<MutexGroup>,
    option_index: IndexMap<String, usize>,
    has_negative_number_optionals: bool,
}

/// How parsing ends when it doesn't give a namespace: what goes to stdout and stderr, and the
/// exit status.
#[derive(Debug, Clone, PartialEq)]
pub struct Exit {
    pub status: i32,
    pub stdout: String,
    pub stderr: String,
}

pub type Namespace = IndexMap<String, Py>;

fn negative_number(s: &str) -> bool {
    crate::re!(r"^-\d+$|^-\d*\.\d+$").is_match(s)
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// `'%*s%s' % (n, '', s)`.
fn pad(n: usize) -> String {
    " ".repeat(n)
}

impl Parser {
    pub fn new(prog: &str) -> Parser {
        let mut p = Parser {
            prog: prog.to_string(),
            usage: None,
            description: None,
            epilog: None,
            raw: false,
            allow_abbrev: true,
            actions: Vec::new(),
            groups: Vec::new(),
            mutex: Vec::new(),
            option_index: IndexMap::new(),
            has_negative_number_optionals: false,
        };
        p.groups.push(Group {
            title: Some("positional arguments".into()),
            description: None,
            actions: Vec::new(),
        });
        p.groups.push(Group {
            title: Some("options".into()),
            description: None,
            actions: Vec::new(),
        });
        p.add(
            &["-h", "--help"],
            Opts::new()
                .kind(Kind::Help)
                .suppress_default()
                .help("show this help message and exit"),
        );
        p
    }

    pub fn description(mut self, text: &str) -> Parser {
        self.description = Some(text.to_string());
        self
    }

    pub fn epilog(mut self, text: &str) -> Parser {
        self.epilog = Some(text.to_string());
        self
    }

    pub fn raw_description(mut self) -> Parser {
        self.raw = true;
        self
    }

    pub fn add_argument_group(&mut self, title: Option<&str>, description: Option<&str>) -> usize {
        self.groups.push(Group {
            title: title.map(str::to_string),
            description: description.map(str::to_string),
            actions: Vec::new(),
        });
        self.groups.len() - 1
    }

    pub fn add_mutually_exclusive_group(&mut self, required: bool) -> usize {
        self.mutex.push(MutexGroup {
            required,
            actions: Vec::new(),
        });
        self.mutex.len() - 1
    }

    /// `parser.add_argument(*names, **opts)`.
    pub fn add(&mut self, names: &[&str], o: Opts) -> usize {
        self.add_to(Into::Parser, names, o)
    }

    pub fn add_to(&mut self, into: Into, names: &[&str], o: Opts) -> usize {
        let positional = names.is_empty() || names.len() == 1 && !names[0].starts_with('-');
        let (option_strings, dest) = if positional {
            (
                Vec::new(),
                o.dest
                    .clone()
                    .unwrap_or_else(|| names.first().map(|n| n.to_string()).unwrap_or_default()),
            )
        } else {
            let longs: Vec<&&str> = names
                .iter()
                .filter(|n| n.len() > 1 && n[1..].starts_with('-'))
                .collect();
            let dest = o.dest.clone().unwrap_or_else(|| {
                let from = longs.first().map_or(names[0], |l| **l);
                from.trim_start_matches('-').replace('-', "_")
            });
            (
                names.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
                dest,
            )
        };
        let mut nargs = o.nargs.clone().unwrap_or(Nargs::One);
        let (mut konst, mut default) = (
            o.konst.clone(),
            o.default.clone().unwrap_or(Default::Value(Py::None)),
        );
        let mut option_strings = option_strings;
        match &o.kind {
            Kind::StoreConst | Kind::AppendConst | Kind::Count => nargs = Nargs::Zero,
            Kind::StoreTrue => {
                nargs = Nargs::Zero;
                konst = Py::Bool(true);
                if o.default.is_none() {
                    default = Default::Value(Py::Bool(false));
                }
            }
            Kind::StoreFalse => {
                nargs = Nargs::Zero;
                konst = Py::Bool(false);
                if o.default.is_none() {
                    default = Default::Value(Py::Bool(true));
                }
            }
            Kind::Help | Kind::Version(_) => {
                nargs = Nargs::Zero;
                if o.default.is_none() {
                    default = Default::Suppress;
                }
            }
            Kind::BooleanOptional => {
                nargs = Nargs::Zero;
                let mut all = Vec::new();
                for s in option_strings {
                    all.push(s.clone());
                    if let Some(rest) = s.strip_prefix("--") {
                        all.push(format!("--no-{rest}"));
                    }
                }
                option_strings = all;
            }
            _ => {}
        }
        let help = match (&o.kind, &o.help) {
            (Kind::Version(_), None) => {
                Some(Some("show program's version number and exit".to_string()))
            }
            (_, h) => h.clone(),
        };
        let required = if positional {
            !matches!(nargs, Nargs::Optional | Nargs::ZeroOrMore)
                || nargs == Nargs::ZeroOrMore && o.default.is_none()
        } else {
            o.required.unwrap_or(false)
        };
        let dest = if matches!(o.kind, Kind::Help | Kind::Version(_)) && o.dest.is_none() {
            "==SUPPRESS==".to_string()
        } else {
            dest
        };
        let arg = Arg {
            option_strings: option_strings.clone(),
            dest,
            nargs,
            konst,
            default,
            typ: o.typ.clone(),
            choices: o.choices.clone(),
            required,
            help,
            metavar: o.metavar.clone(),
            kind: o.kind.clone(),
        };
        self.actions.push(arg);
        let i = self.actions.len() - 1;
        for s in &option_strings {
            self.option_index.insert(s.clone(), i);
            if negative_number(s) {
                self.has_negative_number_optionals = true;
            }
        }
        let own = if positional { 0 } else { 1 };
        match into {
            Into::Parser => self.groups[own].actions.push(i),
            Into::Group(g) => self.groups[g].actions.push(i),
            Into::Mutex(m, g) => {
                self.mutex[m].actions.push(i);
                self.groups[g.unwrap_or(own)].actions.push(i);
            }
        }
        i
    }

    fn defaults(&self) -> Namespace {
        let mut ns = Namespace::new();
        for a in &self.actions {
            if a.dest != "==SUPPRESS=="
                && !ns.contains_key(&a.dest)
                && let Default::Value(v) = &a.default
            {
                ns.insert(a.dest.clone(), v.clone());
            }
        }
        ns
    }

    // ---------------------------------------------------------------------------- parsing

    /// `parser.parse_args(argv)`.
    pub fn parse_args(&self, argv: &[String], width: usize) -> Result<Namespace, Exit> {
        let (ns, extras) = self.parse_known_args(argv, width)?;
        if !extras.is_empty() {
            return Err(self.error(
                &format!("unrecognized arguments: {}", extras.join(" ")),
                width,
            ));
        }
        Ok(ns)
    }

    pub fn parse_known_args(
        &self,
        argv: &[String],
        width: usize,
    ) -> Result<(Namespace, Vec<String>), Exit> {
        let mut ns = self.defaults();
        match self.parse_known(argv, &mut ns, width) {
            Ok(extras) => Ok((ns, extras)),
            Err(Stop::Argument(e)) => Err(self.error(&e, width)),
            Err(Stop::Exit(x)) => Err(x),
        }
    }

    /// `_parse_optional(arg_string)`: (action, option string, sep, explicit arg), or None for a
    /// positional.
    fn parse_optional(&self, arg: &str) -> Result<Option<OptionTuple>, Stop> {
        if arg.is_empty() || !arg.starts_with('-') {
            return Ok(None);
        }
        if let Some(&i) = self.option_index.get(arg) {
            return Ok(Some((Some(i), arg.to_string(), None, None)));
        }
        if chars(arg) == 1 {
            return Ok(None);
        }
        if let Some((opt, explicit)) = arg.split_once('=')
            && let Some(&i) = self.option_index.get(opt)
        {
            return Ok(Some((
                Some(i),
                opt.to_string(),
                Some("=".into()),
                Some(explicit.to_string()),
            )));
        }
        let tuples = self.option_tuples(arg);
        if tuples.len() > 1 {
            // (parser.error at once, before any action is taken)
            let options: Vec<String> = tuples.iter().map(|t| t.1.clone()).collect();
            return Err(Stop::Argument(format!(
                "ambiguous option: {arg} could match {}",
                options.join(", ")
            )));
        }
        if let Some(t) = tuples.into_iter().next() {
            return Ok(Some(t));
        }
        if negative_number(arg) && !self.has_negative_number_optionals {
            return Ok(None);
        }
        if arg.contains(' ') {
            return Ok(None);
        }
        Ok(Some((None, arg.to_string(), None, None)))
    }

    fn option_tuples(&self, option_string: &str) -> Vec<OptionTuple> {
        let mut out = Vec::new();
        let second_dash = option_string.chars().nth(1) == Some('-');
        if second_dash {
            if self.allow_abbrev {
                let (prefix, sep, explicit) = match option_string.split_once('=') {
                    Some((p, e)) => (p.to_string(), Some("=".to_string()), Some(e.to_string())),
                    None => (option_string.to_string(), None, None),
                };
                for (s, &i) in &self.option_index {
                    if s.starts_with(&prefix) {
                        out.push((Some(i), s.clone(), sep.clone(), explicit.clone()));
                    }
                }
            }
        } else {
            let short: String = option_string.chars().take(2).collect();
            let short_explicit: String = option_string.chars().skip(2).collect();
            for (s, &i) in &self.option_index {
                if *s == short {
                    out.push((
                        Some(i),
                        s.clone(),
                        Some(String::new()),
                        Some(short_explicit.clone()),
                    ));
                } else if s.starts_with(option_string) {
                    out.push((Some(i), s.clone(), None, None));
                }
            }
        }
        out
    }

    fn nargs_pattern(&self, a: &Arg) -> String {
        let p = match &a.nargs {
            Nargs::One => "(-*A-*)".to_string(),
            Nargs::Optional => "(-*A?-*)".to_string(),
            Nargs::ZeroOrMore => "(-*[A-]*)".to_string(),
            Nargs::OneOrMore => "(-*A[A-]*)".to_string(),
            Nargs::Remainder => "([-AO]*)".to_string(),
            Nargs::Zero => "(-*-*)".to_string(),
            Nargs::Exactly(n) => format!("(-*{}-*)", vec!["A"; *n].join("-*")),
        };
        if a.option_strings.is_empty() {
            p
        } else {
            p.replace("-*", "").replace('-', "")
        }
    }

    fn match_argument(&self, a: &Arg, pattern: &str) -> Result<usize, String> {
        let re = crate::re::compile(&format!("^(?:{})", self.nargs_pattern(a)), 0)
            .map_err(|e| e.to_string())?;
        match re.match_start(pattern) {
            Some(m) => Ok(m.group(1).map_or(0, |g| g.chars().count())),
            None => Err(match &a.nargs {
                Nargs::One => "expected one argument".into(),
                Nargs::Optional => "expected at most one argument".into(),
                Nargs::OneOrMore => "expected at least one argument".into(),
                Nargs::Exactly(1) => "expected 1 argument".into(),
                Nargs::Exactly(n) => format!("expected {n} arguments"),
                Nargs::Zero => "expected 0 arguments".into(),
                _ => "expected arguments".into(),
            }),
        }
    }

    fn match_partial(&self, actions: &[usize], pattern: &str) -> Vec<usize> {
        for i in (1..=actions.len()).rev() {
            let pat: String = actions[..i]
                .iter()
                .map(|&a| self.nargs_pattern(&self.actions[a]))
                .collect();
            let Ok(re) = crate::re::compile(&format!("^(?:{pat})"), 0) else {
                continue;
            };
            if let Some(m) = re.match_start(pattern) {
                return (1..=i)
                    .map(|g| m.group(g).map_or(0, |x| x.chars().count()))
                    .collect();
            }
        }
        Vec::new()
    }

    fn name_of(&self, i: usize) -> String {
        let a = &self.actions[i];
        if !a.option_strings.is_empty() {
            a.option_strings.join("/")
        } else if let Some(m) = &a.metavar {
            m.clone()
        } else {
            a.dest.clone()
        }
    }

    fn arg_error(&self, i: usize, msg: &str) -> Stop {
        Stop::Argument(format!("argument {}: {msg}", self.name_of(i)))
    }

    fn get_value(&self, i: usize, s: &str) -> Result<Py, Stop> {
        let a = &self.actions[i];
        let (name, got) = match &a.typ {
            Type::Str => return Ok(Py::Str(s.to_string())),
            Type::Int => (
                "int",
                crate::int_from_str(s)
                    .map(Py::Int)
                    .map_err(|_| TypeFailure::Invalid),
            ),
            Type::Float => (
                "float",
                crate::float_from_str(s)
                    .map(Py::Float)
                    .map_err(|_| TypeFailure::Invalid),
            ),
            Type::Named(n, f) => (*n, f(s)),
        };
        got.map_err(|e| match e {
            TypeFailure::Invalid => self.arg_error(
                i,
                &format!("invalid {name} value: {}", Py::Str(s.to_string()).repr()),
            ),
            TypeFailure::Message(m) => self.arg_error(i, &m),
        })
    }

    fn check_value(&self, i: usize, v: &Py) -> Result<(), Stop> {
        let a = &self.actions[i];
        if let Some(choices) = &a.choices
            && !choices.contains(v)
        {
            let listed: Vec<String> = choices.iter().map(Py::repr).collect();
            return Err(self.arg_error(
                i,
                &format!(
                    "invalid choice: {} (choose from {})",
                    v.repr(),
                    listed.join(", ")
                ),
            ));
        }
        Ok(())
    }

    /// `_get_values`: the value, and whether it is the action's default itself.
    fn get_values(&self, i: usize, strings: &[String]) -> Result<(Py, bool), Stop> {
        let a = &self.actions[i];
        let mut strings = strings.to_vec();
        if a.option_strings.is_empty()
            && a.nargs != Nargs::Remainder
            && let Some(p) = strings.iter().position(|s| s == "--")
        {
            strings.remove(p);
        }
        let default = match &a.default {
            Default::Value(v) => Some(v.clone()),
            Default::Suppress => None,
        };
        if strings.is_empty() && a.nargs == Nargs::Optional {
            // (`values is not action.default`: the const is the default itself only when both are None)
            let (value, is_default) = if a.option_strings.is_empty() {
                (default.clone().unwrap_or(Py::None), true)
            } else {
                (
                    a.konst.clone(),
                    a.konst == Py::None && default == Some(Py::None),
                )
            };
            if let Py::Str(s) = &value {
                let v = self.get_value(i, s)?;
                self.check_value(i, &v)?;
                return Ok((v, false));
            }
            return Ok((value, is_default));
        }
        if strings.is_empty() && a.nargs == Nargs::ZeroOrMore && a.option_strings.is_empty() {
            let (value, is_default) = match &default {
                Some(v) if *v != Py::None => (v.clone(), true),
                _ => (Py::List(Vec::new()), false),
            };
            self.check_value(i, &value)?;
            return Ok((value, is_default));
        }
        if strings.len() == 1 && matches!(a.nargs, Nargs::One | Nargs::Optional) {
            let v = self.get_value(i, &strings[0])?;
            self.check_value(i, &v)?;
            return Ok((v, false));
        }
        if a.nargs == Nargs::Remainder {
            let mut out = Vec::new();
            for s in &strings {
                out.push(self.get_value(i, s)?);
            }
            return Ok((Py::List(out), false));
        }
        // (every value converted first, then each checked against the choices)
        let mut out = Vec::new();
        for s in &strings {
            out.push(self.get_value(i, s)?);
        }
        for v in &out {
            self.check_value(i, v)?;
        }
        Ok((Py::List(out), false))
    }

    fn take_action(
        &self,
        ctx: &mut Pass,
        ns: &mut Namespace,
        i: usize,
        strings: &[String],
        option: Option<&str>,
    ) -> Result<(), Stop> {
        ctx.seen.insert(i);
        let (values, is_default) = self.get_values(i, strings)?;
        if !is_default {
            ctx.seen_non_default.insert(i);
            for m in &self.mutex {
                if m.actions.contains(&i) {
                    for &other in &m.actions {
                        if other != i && ctx.seen_non_default.contains(&other) {
                            return Err(self.arg_error(
                                i,
                                &format!("not allowed with argument {}", self.name_of(other)),
                            ));
                        }
                    }
                }
            }
        }
        let a = &self.actions[i];
        ctx.assigned.insert(a.dest.clone());
        match &a.kind {
            Kind::Store => {
                ns.insert(a.dest.clone(), values);
            }
            Kind::StoreConst | Kind::StoreTrue | Kind::StoreFalse => {
                ns.insert(a.dest.clone(), a.konst.clone());
            }
            Kind::Append | Kind::AppendConst => {
                let mut items = match ns.get(&a.dest) {
                    Some(Py::List(x)) => x.clone(),
                    _ => Vec::new(),
                };
                items.push(if a.kind == Kind::AppendConst {
                    a.konst.clone()
                } else {
                    values
                });
                ns.insert(a.dest.clone(), Py::List(items));
            }
            Kind::Count => {
                let n = match ns.get(&a.dest) {
                    Some(Py::Int(n)) => n.clone() + 1,
                    _ => 1.into(),
                };
                ns.insert(a.dest.clone(), Py::Int(n));
            }
            Kind::BooleanOptional => {
                let on = !option.unwrap_or("").starts_with("--no-");
                ns.insert(a.dest.clone(), Py::Bool(on));
            }
            Kind::Help => {
                return Err(Stop::Exit(Exit {
                    status: 0,
                    stdout: self.format_help(ctx.width),
                    stderr: String::new(),
                }));
            }
            Kind::Version(v) => {
                let text = Formatter::new(&self.prog, ctx.width).text_block(v, self.raw);
                return Err(Stop::Exit(Exit {
                    status: 0,
                    stdout: text,
                    stderr: String::new(),
                }));
            }
        }
        Ok(())
    }

    fn parse_known(
        &self,
        argv: &[String],
        ns: &mut Namespace,
        width: usize,
    ) -> Result<Vec<String>, Stop> {
        let mut indices: IndexMap<usize, OptionTuple> = IndexMap::new();
        let mut pattern = String::new();
        let mut it = argv.iter().enumerate();
        while let Some((i, s)) = it.next() {
            if s == "--" {
                pattern.push('-');
                for _ in it.by_ref() {
                    pattern.push('A');
                }
                break;
            }
            match self.parse_optional(s)? {
                None => pattern.push('A'),
                Some(t) => {
                    indices.insert(i, t);
                    pattern.push('O');
                }
            }
        }
        let pat: Vec<char> = pattern.chars().collect();
        let pattern_from =
            |i: usize| -> String { pat.get(i..).map(|x| x.iter().collect()).unwrap_or_default() };
        let mut ctx = Pass {
            width,
            ..Pass::default()
        };
        let mut extras: Vec<String> = Vec::new();
        let mut positionals: Vec<usize> = (0..self.actions.len())
            .filter(|&i| self.actions[i].option_strings.is_empty())
            .collect();
        let max_option = indices.keys().max().copied();
        let mut start = 0usize;

        let consume_positionals = |this: &Parser,
                                   ctx: &mut Pass,
                                   ns: &mut Namespace,
                                   positionals: &mut Vec<usize>,
                                   start: usize|
         -> Result<usize, Stop> {
            let counts = this.match_partial(positionals, &pattern_from(start));
            let mut at = start;
            for (k, n) in counts.iter().enumerate() {
                let strings: Vec<String> = argv[at..at + n].to_vec();
                at += n;
                this.take_action(ctx, ns, positionals[k], &strings, None)?;
            }
            positionals.drain(..counts.len());
            Ok(at)
        };

        if let Some(max) = max_option {
            while start <= max {
                let next = *indices
                    .keys()
                    .filter(|&&k| k >= start)
                    .min()
                    .unwrap_or(&max);
                if start != next {
                    let end = consume_positionals(self, &mut ctx, ns, &mut positionals, start)?;
                    if end > start {
                        start = end;
                        continue;
                    }
                    start = end;
                }
                if !indices.contains_key(&start) {
                    extras.extend(argv[start..next].iter().cloned());
                    start = next;
                }
                start =
                    self.consume_optional(&mut ctx, ns, &indices, argv, &pat, start, &mut extras)?;
            }
        }
        let stop = consume_positionals(self, &mut ctx, ns, &mut positionals, start)?;
        extras.extend(argv[stop.min(argv.len())..].iter().cloned());
        let mut required = Vec::new();
        for (i, a) in self.actions.iter().enumerate() {
            if ctx.seen.contains(&i) {
                continue;
            }
            if a.required {
                required.push(self.name_of(i));
            } else if let Default::Value(Py::Str(d)) = &a.default
                && !ctx.assigned.contains(&a.dest)
                && ns.get(&a.dest) == Some(&Py::Str(d.clone()))
            {
                let v = self.get_value(i, d)?;
                ns.insert(a.dest.clone(), v);
            }
        }
        if !required.is_empty() {
            return Err(Stop::Argument(format!(
                "the following arguments are required: {}",
                required.join(", ")
            )));
        }
        for m in &self.mutex {
            if m.required && !m.actions.iter().any(|i| ctx.seen_non_default.contains(i)) {
                let names: Vec<String> = m
                    .actions
                    .iter()
                    .filter(|&&i| !self.actions[i].suppressed())
                    .map(|&i| self.name_of(i))
                    .collect();
                return Err(Stop::Argument(format!(
                    "one of the arguments {} is required",
                    names.join(" ")
                )));
            }
        }
        Ok(extras)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "consume_optional's closure state, as the original keeps it"
    )]
    fn consume_optional(
        &self,
        ctx: &mut Pass,
        ns: &mut Namespace,
        indices: &IndexMap<usize, OptionTuple>,
        argv: &[String],
        pat: &[char],
        start: usize,
        extras: &mut Vec<String>,
    ) -> Result<usize, Stop> {
        let (mut action, mut option, mut sep, mut explicit) = indices[&start].clone();
        let mut tuples: Vec<(usize, Vec<String>, String)> = Vec::new();
        let stop;
        loop {
            let Some(i) = action else {
                extras.push(argv[start].clone());
                return Ok(start + 1);
            };
            let a = &self.actions[i];
            if let Some(exp) = explicit.clone() {
                let count = self
                    .match_argument(a, "A")
                    .map_err(|m| self.arg_error(i, &m))?;
                let second = option.chars().nth(1).unwrap_or('-');
                if count == 0 && second != '-' && !exp.is_empty() {
                    if sep.as_deref().is_some_and(|x| !x.is_empty()) || exp.starts_with('-') {
                        return Err(self.arg_error(
                            i,
                            &format!("ignored explicit argument {}", Py::Str(exp).repr()),
                        ));
                    }
                    tuples.push((i, Vec::new(), option.clone()));
                    let first = option.chars().next().unwrap_or('-');
                    let c0 = exp.chars().next().unwrap_or_default();
                    let next_option = format!("{first}{c0}");
                    if let Some(&j) = self.option_index.get(&next_option) {
                        action = Some(j);
                        option = next_option;
                        let rest: String = exp.chars().skip(1).collect();
                        if rest.is_empty() {
                            sep = None;
                            explicit = None;
                        } else if let Some(r) = rest.strip_prefix('=') {
                            sep = Some("=".into());
                            explicit = Some(r.to_string());
                        } else {
                            sep = Some(String::new());
                            explicit = Some(rest);
                        }
                    } else {
                        extras.push(format!("{first}{exp}"));
                        stop = start + 1;
                        break;
                    }
                } else if count == 1 {
                    stop = start + 1;
                    tuples.push((i, vec![exp], option.clone()));
                    break;
                } else {
                    return Err(self.arg_error(
                        i,
                        &format!("ignored explicit argument {}", Py::Str(exp).repr()),
                    ));
                }
            } else {
                let from = start + 1;
                let selected: String = pat
                    .get(from..)
                    .map(|x| x.iter().collect())
                    .unwrap_or_default();
                let count = self
                    .match_argument(a, &selected)
                    .map_err(|m| self.arg_error(i, &m))?;
                stop = from + count;
                tuples.push((i, argv[from..stop].to_vec(), option.clone()));
                break;
            }
        }
        for (i, strings, option) in tuples {
            self.take_action(ctx, ns, i, &strings, Some(&option))?;
        }
        Ok(stop)
    }

    // ---------------------------------------------------------------------------- help

    fn error_text(&self, message: &str, width: usize) -> String {
        format!(
            "{}{}: error: {message}\n",
            self.format_usage(width),
            self.prog
        )
    }

    /// `parser.error(message)`: the usage and the message on stderr, status 2.
    pub fn error(&self, message: &str, width: usize) -> Exit {
        Exit {
            status: 2,
            stdout: String::new(),
            stderr: self.error_text(message, width),
        }
    }

    pub fn format_usage(&self, width: usize) -> String {
        let mut f = Formatter::new(&self.prog, width);
        let all: Vec<usize> = (0..self.actions.len()).collect();
        let usage = f.usage(self, &all, "usage: ");
        f.finish(vec![usage])
    }

    pub fn format_help(&self, width: usize) -> String {
        let mut f = Formatter::new(&self.prog, width);
        let all: Vec<usize> = (0..self.actions.len()).collect();
        let mut items: Vec<Item> = vec![Item::Text(f.usage(self, &all, "usage: "))];
        if let Some(d) = &self.description {
            items.push(Item::Desc(d.clone()));
        }
        for g in &self.groups {
            items.push(Item::Section(
                g.title.clone(),
                g.description.clone(),
                g.actions.clone(),
            ));
        }
        if let Some(e) = &self.epilog {
            items.push(Item::Desc(e.clone()));
        }
        // the actions' widest invocation, as add_argument measures them
        for g in &self.groups {
            for &i in &g.actions {
                let a = &self.actions[i];
                if !a.suppressed() {
                    let inv = f.invocation(a);
                    f.max_len = f.max_len.max(chars(&inv) + 2);
                }
            }
        }
        let parts: Vec<String> = items
            .into_iter()
            .map(|it| match it {
                Item::Text(t) => t,
                Item::Desc(d) => f.text_item(&d, self.raw, 0),
                Item::Section(title, desc, actions) => {
                    f.section(self, title.as_deref(), desc.as_deref(), &actions)
                }
            })
            .collect();
        f.finish(parts)
    }
}

type OptionTuple = (Option<usize>, String, Option<String>, Option<String>);

enum Stop {
    /// An ArgumentError's text: `parser.error(...)`.
    Argument(String),
    Exit(Exit),
}

#[derive(Default)]
struct Pass {
    seen: std::collections::HashSet<usize>,
    seen_non_default: std::collections::HashSet<usize>,
    /// dests an action has set (a default left as given is converted after parsing)
    assigned: std::collections::HashSet<String>,
    width: usize,
}

enum Item {
    Text(String),
    Desc(String),
    Section(Option<String>, Option<String>, Vec<usize>),
}

/// HelpFormatter's sizes and the widest invocation.
struct Formatter {
    prog: String,
    width: usize,
    max_help: usize,
    max_len: usize,
}

impl Formatter {
    fn new(prog: &str, width: usize) -> Formatter {
        let w = width as i64;
        let max_help = 24.min((w - 20).max(4)) as usize;
        Formatter {
            prog: prog.to_string(),
            width,
            max_help,
            max_len: 0,
        }
    }

    fn finish(&self, parts: Vec<String>) -> String {
        let text: String = parts.concat();
        if text.is_empty() {
            return text;
        }
        let text = crate::re!(r"\n\n\n+").sub("\n\n", &text, 0).unwrap_or(text);
        format!("{}\n", text.trim_matches('\n'))
    }

    fn metavar(&self, a: &Arg, default: &str) -> String {
        if let Some(m) = &a.metavar {
            m.clone()
        } else if let Some(c) = &a.choices {
            format!(
                "{{{}}}",
                c.iter().map(Py::to_str).collect::<Vec<_>>().join(",")
            )
        } else {
            default.to_string()
        }
    }

    fn format_args(&self, a: &Arg, default: &str) -> String {
        let m = self.metavar(a, default);
        match &a.nargs {
            Nargs::One => m,
            Nargs::Optional => format!("[{m}]"),
            Nargs::ZeroOrMore => format!("[{m} ...]"),
            Nargs::OneOrMore => format!("{m} [{m} ...]"),
            Nargs::Remainder => "...".into(),
            Nargs::Zero => String::new(),
            Nargs::Exactly(n) => vec![m; *n].join(" "),
        }
    }

    fn default_optional(a: &Arg) -> String {
        a.dest.to_uppercase()
    }

    fn invocation(&self, a: &Arg) -> String {
        if a.option_strings.is_empty() {
            return self.metavar(a, &a.dest);
        }
        if a.takes_nothing() {
            return a.option_strings.join(", ");
        }
        let args = self.format_args(a, &Self::default_optional(a));
        a.option_strings
            .iter()
            .map(|o| format!("{o} {args}"))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn actions_usage(&self, p: &Parser, actions: &[usize]) -> String {
        let mut group_actions = std::collections::HashSet::new();
        let mut inserts: std::collections::BTreeMap<usize, String> =
            std::collections::BTreeMap::new();
        for g in &p.mutex {
            let Some(&first) = g.actions.first() else {
                continue;
            };
            let Some(start) = actions.iter().position(|&a| a == first) else {
                continue;
            };
            let end = start + g.actions.len();
            if actions.get(start..end) != Some(&g.actions[..]) {
                continue;
            }
            let mut suppressed = 0;
            for &a in &g.actions {
                group_actions.insert(a);
                if p.actions[a].suppressed() {
                    suppressed += 1;
                }
            }
            let exposed = g.actions.len() - suppressed;
            if exposed == 0 {
                continue;
            }
            let mut put = |at: usize, s: &str| match inserts.get_mut(&at) {
                Some(x) => *x += &format!(" {s}"),
                None => {
                    inserts.insert(at, s.to_string());
                }
            };
            if !g.required {
                put(start, "[");
                put(end, "]");
            } else if exposed > 1 {
                put(start, "(");
                put(end, ")");
            }
            for k in start + 1..end {
                inserts.insert(k, "|".into());
            }
        }
        let mut parts: Vec<Option<String>> = Vec::new();
        for (k, &i) in actions.iter().enumerate() {
            let a = &p.actions[i];
            if a.suppressed() {
                parts.push(None);
                if inserts.get(&k).map(String::as_str) == Some("|") {
                    inserts.remove(&k);
                } else if inserts.get(&(k + 1)).map(String::as_str) == Some("|") {
                    inserts.remove(&(k + 1));
                }
            } else if a.option_strings.is_empty() {
                let mut part = self.format_args(a, &a.dest);
                if group_actions.contains(&i) && part.starts_with('[') && part.ends_with(']') {
                    part = part[1..part.len() - 1].to_string();
                }
                parts.push(Some(part));
            } else {
                let option = &a.option_strings[0];
                let mut part = if a.takes_nothing() {
                    if a.kind == Kind::BooleanOptional {
                        a.option_strings.join(" | ")
                    } else {
                        option.clone()
                    }
                } else {
                    format!(
                        "{option} {}",
                        self.format_args(a, &Self::default_optional(a))
                    )
                };
                if !a.required && !group_actions.contains(&i) {
                    part = format!("[{part}]");
                }
                parts.push(Some(part));
            }
        }
        for (&at, s) in inserts.iter().rev() {
            let at = at.min(parts.len());
            parts.insert(at, Some(s.clone()));
        }
        let text = parts.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let text = crate::re!(r"([\[(]) ")
            .sub(r"\1", &text, 0)
            .unwrap_or_default();
        let text = crate::re!(r" ([\])])")
            .sub(r"\1", &text, 0)
            .unwrap_or_default();
        let text = crate::re!(r"[\[(] *[\])]")
            .sub("", &text, 0)
            .unwrap_or_default();
        crate::text::strip(&text).to_string()
    }

    fn usage(&mut self, p: &Parser, actions: &[usize], prefix: &str) -> String {
        let usage = if let Some(u) = &p.usage {
            u.replace("%(prog)s", &self.prog)
        } else if actions.is_empty() {
            self.prog.clone()
        } else {
            let opts: Vec<usize> = actions
                .iter()
                .copied()
                .filter(|&i| !p.actions[i].option_strings.is_empty())
                .collect();
            let poss: Vec<usize> = actions
                .iter()
                .copied()
                .filter(|&i| p.actions[i].option_strings.is_empty())
                .collect();
            let both: Vec<usize> = opts.iter().chain(poss.iter()).copied().collect();
            let action_usage = self.actions_usage(p, &both);
            let usage = [self.prog.clone(), action_usage]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let text_width = self.width;
            if chars(prefix) + chars(&usage) > text_width {
                let part_re = crate::re!(r"\(.*?\)+(?=\s|$)|\[.*?\]+(?=\s|$)|\S+");
                let opt_parts: Vec<String> = part_re
                    .find_iter(&self.actions_usage(p, &opts))
                    .iter()
                    .map(|m| m.as_str().to_string())
                    .collect();
                let pos_parts: Vec<String> = part_re
                    .find_iter(&self.actions_usage(p, &poss))
                    .iter()
                    .map(|m| m.as_str().to_string())
                    .collect();
                let get_lines =
                    |parts: &[String], indent: &str, prefix: Option<&str>| -> Vec<String> {
                        let mut lines: Vec<String> = Vec::new();
                        let mut line: Vec<String> = Vec::new();
                        let mut line_len: i64 = match prefix {
                            Some(pf) => chars(pf) as i64 - 1,
                            None => chars(indent) as i64 - 1,
                        };
                        for part in parts {
                            if line_len + 1 + chars(part) as i64 > text_width as i64
                                && !line.is_empty()
                            {
                                lines.push(format!("{indent}{}", line.join(" ")));
                                line = Vec::new();
                                line_len = chars(indent) as i64 - 1;
                            }
                            line.push(part.clone());
                            line_len += chars(part) as i64 + 1;
                        }
                        if !line.is_empty() {
                            lines.push(format!("{indent}{}", line.join(" ")));
                        }
                        if prefix.is_some()
                            && let Some(first) = lines.first_mut()
                        {
                            *first = first.chars().skip(chars(indent)).collect();
                        }
                        lines
                    };
                let prog = self.prog.clone();
                let lines: Vec<String> =
                    if (chars(prefix) + chars(&prog)) as f64 <= 0.75 * text_width as f64 {
                        let indent = pad(chars(prefix) + chars(&prog) + 1);
                        let mut with_prog = vec![prog.clone()];
                        if !opt_parts.is_empty() {
                            with_prog.extend(opt_parts.iter().cloned());
                            let mut l = get_lines(&with_prog, &indent, Some(prefix));
                            l.extend(get_lines(&pos_parts, &indent, None));
                            l
                        } else if !pos_parts.is_empty() {
                            with_prog.extend(pos_parts.iter().cloned());
                            get_lines(&with_prog, &indent, Some(prefix))
                        } else {
                            vec![prog.clone()]
                        }
                    } else {
                        let indent = pad(chars(prefix));
                        let all: Vec<String> =
                            opt_parts.iter().chain(pos_parts.iter()).cloned().collect();
                        let mut l = get_lines(&all, &indent, None);
                        if l.len() > 1 {
                            l = get_lines(&opt_parts, &indent, None);
                            l.extend(get_lines(&pos_parts, &indent, None));
                        }
                        let mut out = vec![prog.clone()];
                        out.extend(l);
                        out
                    };
                lines.join("\n")
            } else {
                usage
            }
        };
        format!("{prefix}{usage}\n\n")
    }

    /// `_format_text`: a description or epilog (filled, or as written with Raw...), at an indent.
    fn text_item(&self, text: &str, raw: bool, indent: usize) -> String {
        let text = if text.contains("%(prog)") {
            percent(text, &[("prog", Py::Str(self.prog.clone()))])
        } else {
            text.to_string()
        };
        let width = (self.width as i64 - indent as i64).max(11) as usize;
        format!("{}\n\n", self.fill(&text, width, &pad(indent), raw))
    }

    /// The version action's text (add_text, then format_help).
    fn text_block(&self, text: &str, raw: bool) -> String {
        self.finish(vec![self.text_item(text, raw, 0)])
    }

    fn fill(&self, text: &str, width: usize, indent: &str, raw: bool) -> String {
        if raw {
            return splitlines_keepends(text)
                .into_iter()
                .map(|l| format!("{indent}{l}"))
                .collect();
        }
        let flat = crate::re!(r"\s+", crate::re::ASCII)
            .sub(" ", text, 0)
            .unwrap_or_default();
        crate::textwrap::fill(crate::text::strip(&flat), width, indent, indent)
    }

    fn section(
        &self,
        p: &Parser,
        title: Option<&str>,
        desc: Option<&str>,
        actions: &[usize],
    ) -> String {
        let indent = 2;
        let mut items = String::new();
        if let Some(d) = desc {
            items.push_str(&self.text_item(d, p.raw, indent));
        }
        for &i in actions {
            let a = &p.actions[i];
            if !a.suppressed() {
                items.push_str(&self.action(a, indent));
            }
        }
        if items.is_empty() {
            return String::new();
        }
        let heading = match title {
            Some(t) => format!("{t}:\n"),
            None => String::new(),
        };
        format!("\n{heading}{items}\n")
    }

    fn expand_help(&self, a: &Arg) -> String {
        let help = a.help_text().unwrap_or("");
        let mut params: Vec<(&str, Py)> = vec![
            ("dest", Py::Str(a.dest.clone())),
            ("required", Py::Bool(a.required)),
            ("help", Py::Str(help.to_string())),
            ("prog", Py::Str(self.prog.clone())),
            ("const", a.konst.clone()),
        ];
        if let Default::Value(v) = &a.default {
            params.push(("default", v.clone()));
        }
        if let Some(m) = &a.metavar {
            params.push(("metavar", Py::Str(m.clone())));
        }
        if let Some(c) = &a.choices {
            params.push((
                "choices",
                Py::Str(c.iter().map(Py::to_str).collect::<Vec<_>>().join(", ")),
            ));
        }
        percent(help, &params)
    }

    fn action(&self, a: &Arg, indent: usize) -> String {
        let help_position = (self.max_len + 2).min(self.max_help);
        let help_width = (self.width as i64 - help_position as i64).max(11) as usize;
        let action_width = help_position as i64 - indent as i64 - 2;
        let header = self.invocation(a);
        let help = a.help_text().filter(|h| !crate::text::strip(h).is_empty());
        let mut parts = Vec::new();
        let mut indent_first = 0;
        let header_line;
        if a.help_text().is_none_or(str::is_empty) {
            header_line = format!("{}{header}\n", pad(indent));
        } else if chars(&header) as i64 <= action_width {
            header_line = format!(
                "{}{header:<w$}  ",
                pad(indent),
                w = action_width.max(0) as usize
            );
        } else {
            header_line = format!("{}{header}\n", pad(indent));
            indent_first = help_position;
        }
        parts.push(header_line.clone());
        if let Some(_h) = help {
            let text = self.expand_help(a);
            if !text.is_empty() {
                let flat = crate::re!(r"\s+", crate::re::ASCII)
                    .sub(" ", &text, 0)
                    .unwrap_or_default();
                let lines = crate::textwrap::wrap(crate::text::strip(&flat), help_width, "", "");
                if let Some(first) = lines.first() {
                    parts.push(format!("{}{first}\n", pad(indent_first)));
                }
                for l in lines.iter().skip(1) {
                    parts.push(format!("{}{l}\n", pad(help_position)));
                }
            }
        } else if !header_line.ends_with('\n') {
            parts.push("\n".into());
        }
        parts.concat()
    }
}

/// `str.splitlines(keepends=True)`.
fn splitlines_keepends(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        cur.push(c);
        let ends = match c {
            '\r' => {
                if it.peek() == Some(&'\n') {
                    cur.push('\n');
                    it.next();
                }
                true
            }
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => true,
            _ => false,
        };
        if ends {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `text % params` for `%(name)s`, `%(name)r`, `%(name)d` and `%%`.
fn percent(text: &str, params: &[(&str, Py)]) -> String {
    let mut out = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.peek() {
            Some('%') => {
                it.next();
                out.push('%');
            }
            Some('(') => {
                it.next();
                let name: String = it.by_ref().take_while(|c| *c != ')').collect();
                let conv = it.next().unwrap_or('s');
                let v = params
                    .iter()
                    .find(|(k, _)| *k == name)
                    .map(|(_, v)| v.clone())
                    .unwrap_or(Py::None);
                out.push_str(&match conv {
                    'r' => v.repr(),
                    _ => v.to_str(),
                });
            }
            _ => out.push('%'),
        }
    }
    out
}

/// `shutil.get_terminal_size().columns - 2`: COLUMNS, else stdout's terminal, else 80.
pub fn width_from(columns: Option<&str>, terminal: Option<usize>) -> usize {
    let cols = columns
        .and_then(|c| c.trim().parse::<i64>().ok())
        .filter(|c| *c > 0)
        .map(|c| c as usize);
    cols.or(terminal).unwrap_or(80).saturating_sub(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Dict;

    fn get<'a>(d: &'a Dict, k: &str) -> &'a Py {
        d.get_str(k).unwrap_or(&Py::None)
    }

    /// A parser from rust/tools/argparse_cases.py's spec.
    fn build(s: &Dict) -> Parser {
        let mut p = Parser::new(&get(s, "prog").to_str());
        if let Py::Str(d) = get(s, "description") {
            p.description = Some(d.clone());
        }
        if let Py::Str(e) = get(s, "epilog") {
            p.epilog = Some(e.clone());
        }
        p.raw = get(s, "raw").truthy();
        let mut groups = Vec::new();
        if let Py::List(gs) = get(s, "groups") {
            for g in gs {
                let Py::Dict(g) = g else { continue };
                let title = get(g, "title").to_str();
                let desc = match get(g, "description") {
                    Py::Str(x) => Some(x.clone()),
                    _ => None,
                };
                groups.push(p.add_argument_group(Some(&title), desc.as_deref()));
            }
        }
        let mut mutex = Vec::new();
        if let Py::List(ms) = get(s, "mutex") {
            for m in ms {
                let Py::Dict(m) = m else { continue };
                mutex.push(p.add_mutually_exclusive_group(get(m, "required").truthy()));
            }
        }
        if let Py::List(args) = get(s, "args") {
            for a in args {
                let Py::Dict(a) = a else { continue };
                if a.get_str("skip").is_some() {
                    continue;
                }
                let names: Vec<String> = match get(a, "names") {
                    Py::List(x) => x.iter().map(Py::to_str).collect(),
                    _ => Vec::new(),
                };
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                let Py::Dict(kw) = get(a, "kwargs") else {
                    continue;
                };
                let mut o = Opts::new();
                if let Some(v) = kw.get_str("action") {
                    o.kind = match v.to_str().as_str() {
                        "store_true" => Kind::StoreTrue,
                        "store_const" => Kind::StoreConst,
                        "append" => Kind::Append,
                        "count" => Kind::Count,
                        "boolean" => Kind::BooleanOptional,
                        "version" => Kind::Version(get(kw, "version").to_str()),
                        _ => Kind::Store,
                    };
                }
                if let Some(v) = kw.get_str("const") {
                    o.konst = v.clone();
                }
                if let Some(v) = kw.get_str("type") {
                    o.typ = if v.to_str() == "int" {
                        Type::Int
                    } else {
                        Type::Float
                    };
                }
                if let Some(Py::List(c)) = kw.get_str("choices") {
                    o.choices = Some(c.clone());
                }
                if let Some(v) = kw.get_str("nargs") {
                    o.nargs = Some(match v {
                        Py::Int(n) => Nargs::Exactly(n.to_string().parse().unwrap_or(1)),
                        other => match other.to_str().as_str() {
                            "?" => Nargs::Optional,
                            "*" => Nargs::ZeroOrMore,
                            "+" => Nargs::OneOrMore,
                            _ => Nargs::Remainder,
                        },
                    });
                }
                if let Some(v) = kw.get_str("metavar") {
                    o.metavar = Some(v.to_str());
                }
                if let Some(v) = kw.get_str("default") {
                    o.default = Some(Default::Value(v.clone()));
                }
                if let Some(v) = kw.get_str("required") {
                    o.required = Some(v.truthy());
                }
                if let Some(v) = kw.get_str("dest") {
                    o.dest = Some(v.to_str());
                }
                if let Some(v) = kw.get_str("help") {
                    o.help = Some(if v.to_str() == "==SUPPRESS==" {
                        None
                    } else {
                        Some(v.to_str())
                    });
                }
                let into = match get(a, "where") {
                    Py::Str(w) if w == "mutex" => Into::Mutex(mutex[0], None),
                    Py::Int(g) => Into::Group(groups[g.to_string().parse::<usize>().unwrap_or(0)]),
                    _ => Into::Parser,
                };
                p.add_to(into, &names, o);
            }
        }
        p
    }

    /// ARGPARSE_CASES=<json from rust/tools/argparse_cases.py>: CPython's answers.
    #[test]
    #[ignore]
    fn as_cpython() {
        let Ok(path) = std::env::var("ARGPARSE_CASES") else {
            return;
        };
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let Ok(Py::List(cases)) = crate::json_loads(&text) else {
            panic!("no cases");
        };
        let mut bad = 0;
        for c in &cases {
            let Py::Dict(c) = c else { continue };
            let Py::Dict(s) = get(c, "spec") else {
                continue;
            };
            let p = build(s);
            let argv: Vec<String> = match get(c, "argv") {
                Py::List(x) => x.iter().map(Py::to_str).collect(),
                _ => Vec::new(),
            };
            let width: usize = get(c, "width").to_str().parse().unwrap_or(78);
            let (ns, status, out, err) = match p.parse_args(&argv, width) {
                Ok(ns) => {
                    let mut d = Dict::new();
                    for (k, v) in ns {
                        d.insert(Py::Str(k), v);
                    }
                    (Py::Dict(d), Py::None, String::new(), String::new())
                }
                Err(x) => (Py::None, Py::Int(x.status.into()), x.stdout, x.stderr),
            };
            let want = (
                get(c, "ns").clone(),
                get(c, "status").clone(),
                get(c, "stdout").to_str(),
                get(c, "stderr").to_str(),
            );
            // (compared by repr: NaN is NaN)
            if (ns.repr(), status.clone(), out.clone(), err.clone())
                != (
                    want.0.repr(),
                    want.1.clone(),
                    want.2.clone(),
                    want.3.clone(),
                )
            {
                bad += 1;
                if bad <= 8 {
                    eprintln!("=== {:?} {argv:?} width {width}", get(s, "prog").to_str());
                    if ns.repr() != want.0.repr() {
                        eprintln!("ns want {:?}\n   got  {:?}", want.0.repr(), ns.repr());
                    }
                    if status != want.1 {
                        eprintln!("status want {:?} got {:?}", want.1, status);
                    }
                    if out != want.2 {
                        eprintln!("stdout want:\n{}\n--- got:\n{}", want.2, out);
                    }
                    if err != want.3 {
                        eprintln!("stderr want:\n{}\n--- got:\n{}", want.3, err);
                    }
                }
            }
        }
        assert_eq!(bad, 0, "{bad} of {} differ", cases.len());
    }

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_and_words_errors() {
        let mut p = Parser::new("prog");
        p.add(
            &["-n", "--limit"],
            Opts::new().typ(Type::Int).default_value(Py::Int(30.into())),
        );
        p.add(&["query"], Opts::new().nargs(Nargs::OneOrMore));
        let ns = p
            .parse_args(&argv(&["-n", "5", "a", "b"]), 78)
            .map_err(|e| e.stderr)
            .unwrap();
        assert_eq!(ns.get("limit"), Some(&Py::Int(5.into())));
        let e = p.parse_args(&argv(&["a", "-n", "5", "b"]), 78).unwrap_err();
        assert!(
            e.stderr
                .ends_with("prog: error: unrecognized arguments: b\n"),
            "{}",
            e.stderr
        );
        let e = p.parse_args(&argv(&["-n", "x", "a"]), 78).unwrap_err();
        assert!(
            e.stderr
                .ends_with("prog: error: argument -n/--limit: invalid int value: 'x'\n"),
            "{}",
            e.stderr
        );
        let e = p.parse_args(&argv(&[]), 78).unwrap_err();
        assert!(
            e.stderr
                .contains("the following arguments are required: query")
        );
    }
}

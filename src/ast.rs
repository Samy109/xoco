//! The syntax tree, exactly as written.
use crate::diag::Span;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Read,
    Mut,
    Own,
}

#[derive(Clone, Debug)]
pub struct Name {
    pub s: String,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Type {
    pub kind: TypeKind,
    pub span: Span,
}

impl Type {
    /// The same type, wherever it is written.
    pub fn same(&self, o: &Type) -> bool {
        let all = |a: &[Type], b: &[Type]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same(b));
        match (&self.kind, &o.kind) {
            (TypeKind::Named(a, xs), TypeKind::Named(b, ys)) => a == b && all(xs, ys),
            (TypeKind::Nullable(a), TypeKind::Nullable(b)) => a.same(b),
            (TypeKind::Tuple(a), TypeKind::Tuple(b)) => all(a, b),
            _ => false,
        }
    }

    /// The type with other types in place of some names: `T` becomes `Int`.
    pub fn with(&self, known: &std::collections::HashMap<String, Type>) -> Type {
        let all = |ts: &[Type]| ts.iter().map(|t| t.with(known)).collect();
        let kind = match &self.kind {
            TypeKind::Named(n, a) if a.is_empty() && known.contains_key(n) => return known[n].clone(),
            TypeKind::Named(n, a) => TypeKind::Named(n.clone(), all(a)),
            TypeKind::Nullable(t) => TypeKind::Nullable(Box::new(t.with(known))),
            TypeKind::Tuple(ts) => TypeKind::Tuple(all(ts)),
            TypeKind::Fn(ps, r) => TypeKind::Fn(all(ps), Box::new(r.with(known))),
        };
        Type { kind, span: self.span }
    }
}

#[derive(Clone, Debug)]
pub enum TypeKind {
    Named(String, Vec<Type>),
    Nullable(Box<Type>),
    Tuple(Vec<Type>),
    Fn(Vec<Type>, Box<Type>),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: EK,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    /// `>>>`, which fills up with zeros
    Ushr,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
    In,
    NotIn,
    Elvis,
    Range,
    RangeUntil,
    DownTo,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub name: Option<Name>,
    pub mode: Mode,
    pub expr: Expr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Pat {
    Name(Name),
    Tuple(Vec<Name>),
}

#[derive(Clone, Debug)]
pub struct LambdaParam {
    pub pat: Pat,
    pub ty: Option<Type>,
}

#[derive(Clone, Debug)]
pub struct Lambda {
    /// Compiler-made: the body of a function, so `return` ends it.
    pub whole: bool,
    /// `x -> { ... return x; ... }`: as above, but the result is worked out.
    pub open: bool,
    /// `None` when written without `->`; it may then use `it`.
    pub params: Option<Vec<LambdaParam>>,
    pub body: Block,
}

#[derive(Clone, Debug)]
pub enum TemplatePart {
    Lit(String),
    Code(Expr),
}

#[derive(Clone, Debug)]
pub enum EK {
    Int(i64),
    Float(f64),
    Str(String),
    Template(Vec<TemplatePart>),
    Char(char),
    Bool(bool),
    Null,
    Name(String),
    This,
    List(Vec<Expr>),
    Map(Vec<(Expr, Expr)>),
    Comp { body: Box<Expr>, loops: Vec<CompLoop> },
    /// `[k: v for ...]`
    MapComp { key: Box<Expr>, value: Box<Expr>, loops: Vec<CompLoop> },
    Tuple(Vec<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call { callee: Box<Expr>, targs: Vec<Type>, args: Vec<Arg> },
    Field { obj: Box<Expr>, name: Name, safe: bool },
    Index(Box<Expr>, Box<Expr>),
    NotNull(Box<Expr>),
    /// `value as Type`, or `value as? Type`, which gives `null` if it is something else
    As(Box<Expr>, Type, bool),
    /// `Dog::name` or `dog::bark`: a function to hand over
    Refer(Box<Expr>, Name),
    /// `i++`: what it does, and the same with the value it gives
    Step(Box<Stmt>, Box<Expr>),
    /// `val a: Int`, which gets its value later.
    Later,
    Lambda(Lambda),
    If { cond: Box<Expr>, then: Box<Expr>, els: Option<Box<Expr>> },
    When { mode: Mode, subject: Option<Box<Expr>>, arms: Vec<Arm> },
    Block(Block),
    Try(Box<Expr>),
    TryCatch { body: Block, catches: Vec<Catch> },
    /// `finally { }` around a value.
    Finally { body: Box<Expr>, cleanup: Block },
    Throw(Box<Expr>),
    Return(Option<Box<Expr>>),
    /// With the label of the loop, if one is named.
    Break(Option<Name>),
    Continue(Option<Name>),
    /// Compiler-made: an already checked expression (index into a side table).
    Lowered(usize),
    /// `value is Type`
    Is(Box<Expr>, Type),
    /// Compiler-made: the body of an inlined lambda.
    Inlined(Box<Expr>),
}

/// `catch (e: Problem) { ... }`
#[derive(Clone, Debug)]
pub struct Catch {
    pub var: Name,
    pub ty: Option<Type>,
    pub handler: Block,
}

/// `for pat in iter if cond` inside `[...]`.
#[derive(Clone, Debug)]
pub struct CompLoop {
    pub pat: Pat,
    pub iter: Expr,
    pub cond: Option<Expr>,
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub pats: Vec<Pattern>,
    pub guard: Option<Expr>,
    pub body: Expr,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Pattern {
    pub kind: PK,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum PK {
    Wild,
    Null,
    Lit(Box<Expr>),
    Range(Box<Expr>, Box<Expr>, bool),
    /// A lower-case name binds; anything else names a variant or class.
    Name(Vec<Name>, Option<Vec<Pattern>>),
    Tuple(Vec<Pattern>),
    /// `Circle c`: the value is a `Circle`; call it `c`.
    Typed(Type, Name),
    /// Condition of a `when` without a subject.
    Cond(Box<Expr>),
}

#[derive(Clone, Debug)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: SK,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum SK {
    Let { mutable: bool, pat: Pat, ty: Option<Type>, init: Expr },
    Assign { target: Expr, op: Option<BinOp>, value: Expr },
    Expr(Expr),
    /// `step` runs after every round, as in `for (var i = 0; i < 9; i++)`.
    While { label: Option<Name>, cond: Expr, body: Expr, step: Option<Block> },
    For { label: Option<Name>, mode: Mode, pat: Pat, ty: Option<Type>, iter: Expr, body: Expr },
    /// A function inside a function.
    Fun(Box<Fun>),
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: Name,
    pub mode: Mode,
    pub ty: Type,
    pub default: Option<Expr>,
    /// `names: String...`: takes the rest of the arguments as a list.
    pub many: bool,
}

#[derive(Clone, Debug)]
pub struct TParam {
    pub name: Name,
    pub bounds: Vec<Type>,
}

#[derive(Clone, Debug)]
pub enum FnBody {
    Expr(Expr),
    Block(Block),
    None,
}

#[derive(Clone, Debug)]
pub struct Fun {
    pub name: Name,
    pub tparams: Vec<TParam>,
    pub recv: Option<Type>,
    pub self_mode: Mode,
    pub is_static: bool,
    pub is_override: bool,
    pub is_abstract: bool,
    pub is_final: bool,
    pub private: bool,
    /// Only for the class itself and its child classes.
    pub protected: bool,
    /// `val area: Float get() = ...`: used without parentheses.
    pub getter: bool,
    /// Every `return` in it gives `this`.
    pub fluent: bool,
    /// The body is in another language.
    pub native: bool,
    /// `@Deprecated("use that instead")`
    pub old: Option<String>,
    pub params: Vec<Param>,
    pub ret: Option<Type>,
    pub throws: Option<Type>,
    pub body: FnBody,
}

impl Fun {
    /// A plain function without parameters.
    pub fn new(name: Name, body: FnBody) -> Fun {
        Fun {
            name,
            tparams: vec![],
            recv: None,
            self_mode: Mode::Read,
            is_static: false,
            fluent: false,
            is_override: false,
            is_abstract: false,
            is_final: false,
            private: false,
            protected: false,
            getter: false,
            native: false,
            old: None,
            params: vec![],
            ret: None,
            throws: None,
            body,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: Name,
    pub ty: Option<Type>,
    pub mutable: bool,
    pub private: bool,
    pub protected: bool,
    pub is_override: bool,
    /// Default value (constructor field) or initializer (body property).
    pub init: Option<Expr>,
    pub many: bool,
}

#[derive(Clone, Debug)]
pub struct Class {
    pub name: Name,
    pub data: bool,
    pub tparams: Vec<TParam>,
    pub ctor: Vec<Field>,
    pub props: Vec<Field>,
    /// `: Animal(name)`
    pub parent: Option<(Type, Vec<Arg>)>,
    pub is_abstract: bool,
    pub is_final: bool,
    /// All children are in the same file, so `when` can cover them.
    pub sealed: bool,
    /// `class Temp private(...)`
    pub private_ctor: bool,
    /// `object Config { ... }`: there is just one.
    pub object: bool,
    /// Something of a library, in another language.
    pub native: bool,
    pub ifaces: Vec<Type>,
    /// `: Shape by inner`: what `inner` does for this class.
    pub helpers: Vec<(Type, Name)>,
    pub methods: Vec<Fun>,
    /// Fields that get their value in `init`, or `late`.
    pub late: Vec<String>,
    /// `static val`, with whether it is private and protected.
    pub statics: Vec<(Global, bool, bool)>,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: Name,
    pub fields: Vec<Field>,
}

#[derive(Clone, Debug)]
pub struct Enum {
    pub name: Name,
    pub tparams: Vec<TParam>,
    pub variants: Vec<Variant>,
    pub ifaces: Vec<Type>,
    pub methods: Vec<Fun>,
}

#[derive(Clone, Debug)]
pub struct Interface {
    pub name: Name,
    pub sealed: bool,
    pub tparams: Vec<TParam>,
    /// Interfaces that this one builds on.
    pub parents: Vec<Type>,
    pub methods: Vec<Fun>,
}

#[derive(Clone, Debug)]
pub struct Global {
    /// `static var`: inside it is a `Shared`.
    pub changes: bool,
    pub name: Name,
    pub ty: Option<Type>,
    pub init: Expr,
}

#[derive(Default)]
pub struct Module {
    /// Variables of a program without `main`, which its functions cannot see.
    pub script: Vec<String>,
    /// `typealias Grid = List<List<Int>>`
    pub aliases: Vec<(Name, Type)>,
    /// Dotted path, as in `import shapes.circle`.
    pub imports: Vec<Vec<Name>>,
    /// Names marked `private`: visible in this file only.
    pub hidden: Vec<String>,
    pub funs: Vec<Fun>,
    pub classes: Vec<Class>,
    pub enums: Vec<Enum>,
    pub interfaces: Vec<Interface>,
    pub globals: Vec<Global>,
    pub said: Vec<Said>,
    /// Names after `final List<Int>`: the list may change, but not become another one.
    pub finals: Vec<Span>,
    /// Changing values of an object without a class.
    pub autos: Vec<Span>,
    /// `new Dog[5]`, which is full of `null`.
    pub nulls: Vec<Span>,
}

/// A name in a constructor as in Java, for editors: the constructor itself does not
/// exist any more after reading it.
#[derive(Clone, Debug)]
pub struct Said {
    /// Where the name of the class was declared.
    pub class: Span,
    pub at: Span,
    pub what: What,
}
#[derive(Clone, Debug)]
pub enum What {
    Class,
    Field(String),
    /// A parameter, everywhere it is used.
    Param(String, Vec<Span>),
    /// The `super` or `this` of `super(...)` and `this(...)`.
    Super,
    This,
}

//! Sözdizim ağacı.

use alloc::boxed::Box;
use alloc::rc::Rc;
use alloc::vec::Vec;

use crate::str::JsStr;

/// Ad numarası (bkz. [`crate::lexer::Names`])
pub type Atom = u32;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Exp,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    UShr,
    Eq,
    Ne,
    SEq,
    SNe,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    InstanceOf,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Logic {
    And,
    Or,
    Nullish,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Un {
    Neg,
    Plus,
    Not,
    BitNot,
    Typeof,
    Void,
    Delete,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AssignOp {
    Set,
    Bin(Bin),
    Logic(Logic),
}

#[derive(Debug)]
pub enum PropKey {
    Name(Atom),
    Num(f64),
    Computed(Expr),
    Private(Atom),
}

#[derive(Debug)]
pub enum PropDef {
    KeyValue(PropKey, Expr),
    /// `{a}` ya da yalnızca desende geçerli `{a = 1}`
    Short(Atom, Option<Expr>, u32),
    Method(PropKey, Rc<Func>),
    Get(PropKey, Rc<Func>),
    Set(PropKey, Rc<Func>),
    Spread(Expr),
}

#[derive(Debug)]
pub enum Arg {
    Expr(Expr),
    Spread(Expr),
    Hole,
}

#[derive(Debug)]
pub enum Expr {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    /// Desteklenmez: çalışınca hata verir
    BigInt,
    Str(JsStr),
    Regex(JsStr, JsStr),
    /// Parçalar (pişmiş, ham) ve aradaki ifadeler
    Template(Vec<JsStr>, Vec<Expr>),
    Tagged(Box<Expr>, Vec<(Option<JsStr>, JsStr)>, Vec<Expr>, u32),
    Ident(Atom, u32),
    This,
    NewTarget,
    ImportMeta,
    Array(Vec<Arg>),
    Object(Vec<PropDef>),
    Func(Rc<Func>),
    Class(Box<Class>),
    Unary(Un, Box<Expr>),
    /// (artış, önek mi, hedef)
    Update(bool, bool, Box<Expr>, u32),
    Binary(Bin, Box<Expr>, Box<Expr>, u32),
    Logic(Logic, Box<Expr>, Box<Expr>),
    Cond(Box<Expr>, Box<Expr>, Box<Expr>),
    Assign(AssignOp, Box<Target>, Box<Expr>, u32),
    Seq(Vec<Expr>),
    Member(Box<Expr>, Atom, u32),
    Index(Box<Expr>, Box<Expr>, u32),
    Private(Box<Expr>, Atom, u32),
    PrivateIn(Atom, Box<Expr>),
    SuperMember(Box<Expr>, u32),
    SuperCall(Vec<Arg>, u32),
    Call(Box<Expr>, Vec<Arg>, u32),
    New(Box<Expr>, Vec<Arg>, u32),
    /// Zincirdeki `?.`: sol yan boşsa bütün [`Expr::Chain`] `undefined` olur
    Optional(Box<Expr>),
    Chain(Box<Expr>),
    Yield(Option<Box<Expr>>, bool),
    Await(Box<Expr>, u32),
    Import(Box<Expr>, u32),
    /// Atandığı adı alan adsız sınıf
    Tagless(Atom, Box<Class>),
    /// Ayraç içindeki ifade; atama hedefi ve ad verme denetimi için saklanır
    Paren(Box<Expr>),
}

/// Atama hedefi ya da bağlama deseni
#[derive(Debug)]
pub enum Target {
    Ident(Atom, u32),
    /// Üye ifadesi (yalnızca atamada)
    Expr(Expr),
    Array(Vec<Option<Elem>>, Option<Box<Target>>),
    Object(Vec<(PropKey, Elem)>, Option<Box<Target>>),
}

#[derive(Debug)]
pub struct Elem {
    pub target: Target,
    pub default: Option<Expr>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FuncKind {
    Normal,
    Arrow,
    Method,
    Getter,
    Setter,
    Constructor,
    Derived,
    /// Sınıf alanlarını kuran yapay işlev
    Fields,
}

#[derive(Debug)]
pub struct Func {
    pub name: Option<Atom>,
    pub kind: FuncKind,
    pub is_async: bool,
    pub generator: bool,
    pub params: Vec<Elem>,
    pub rest: Option<Target>,
    pub body: Vec<Stmt>,
    /// Ok işlevinin ifade gövdesi `body`de tek `Return`dür
    pub strict: bool,
    /// İçteki işlevlerin andığı adlar
    pub inner: Vec<Atom>,
    /// Bu işlevin kendisinin andığı adlar arasında `arguments`, `eval` var mı
    pub uses_args: bool,
    pub uses_this: bool,
    /// Kaynaktaki yeri (bayt)
    pub span: (usize, usize),
    /// Adlandırılmış işlev ifadesi: ad kendi gövdesinde görünür
    pub self_name: bool,
    pub line: u32,
}

#[derive(Debug)]
pub enum MemberKind {
    Method,
    Get,
    Set,
}

#[derive(Debug)]
pub enum ClassItem {
    Method {
        is_static: bool,
        key: PropKey,
        kind: MemberKind,
        func: Rc<Func>,
    },
    /// Alan başlatıcısı ayrı bir işlevdir (gövdesi tek `return`)
    Field {
        is_static: bool,
        key: PropKey,
        value: Option<Rc<Func>>,
    },
    StaticBlock(Rc<Func>),
}

#[derive(Debug)]
pub struct Class {
    pub name: Option<Atom>,
    pub parent: Option<Expr>,
    pub ctor: Option<Rc<Func>>,
    pub items: Vec<ClassItem>,
    pub span: (usize, usize),
    /// Sınıf içindeki işlevlerin andığı adlar
    pub inner: Vec<Atom>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Decl {
    Var,
    Let,
    Const,
}

#[derive(Debug)]
pub enum ForInit {
    None,
    Decl(Decl, Vec<(Target, Option<Expr>)>),
    Expr(Expr),
}

#[derive(Debug)]
pub enum ForHead {
    Decl(Decl, Target),
    Target(Target),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ForKind {
    In,
    Of,
    AwaitOf,
}

#[derive(Debug)]
pub enum Stmt {
    Empty,
    Expr(Expr),
    Decl(Decl, Vec<(Target, Option<Expr>)>, u32),
    Func(Rc<Func>),
    Class(Class),
    Return(Option<Expr>),
    If(Expr, Box<Stmt>, Option<Box<Stmt>>),
    For(ForInit, Option<Expr>, Option<Expr>, Box<Stmt>),
    ForIn(ForKind, ForHead, Expr, Box<Stmt>, u32),
    /// `with`: nesne "%with N" adlı gizli değişkende durur
    With(Expr, Atom, Box<Stmt>),
    While(Expr, Box<Stmt>),
    DoWhile(Box<Stmt>, Expr),
    Block(Vec<Stmt>),
    Break(Option<Atom>),
    Continue(Option<Atom>),
    Throw(Expr, u32),
    Try(Vec<Stmt>, Option<(Option<Target>, Vec<Stmt>)>, Option<Vec<Stmt>>),
    Switch(Expr, Vec<(Option<Expr>, Vec<Stmt>)>),
    Label(Atom, Box<Stmt>),
}

#[derive(Clone, Debug)]
pub struct Import {
    pub from: JsStr,
    /// (dışarıdaki ad ya da `*` için `None`, yerel ad)
    pub names: Vec<(Option<Atom>, Atom)>,
}

#[derive(Debug)]
pub enum Export {
    /// (yerel, dışa verilen)
    Local(Atom, Atom),
    /// Başka modülden: (oradaki ad ya da `None` = tümü, dışa verilen ad ya da `None`)
    From(JsStr, Option<Atom>, Option<Atom>),
}

#[derive(Debug)]
pub struct Program {
    pub func: Func,
    pub imports: Vec<Import>,
    pub exports: Vec<Export>,
    /// Bütün istenen modüller, sırasıyla
    pub requests: Vec<JsStr>,
}

impl Func {
    /// Gövdesi ve parametreleri boş eşi
    pub fn head(&self) -> Func {
        Func {
            name: self.name,
            kind: self.kind,
            is_async: self.is_async,
            generator: self.generator,
            params: Vec::new(),
            rest: None,
            body: Vec::new(),
            strict: self.strict,
            inner: self.inner.clone(),
            uses_args: false,
            uses_this: false,
            span: self.span,
            self_name: false,
            line: self.line,
        }
    }
}

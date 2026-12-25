//! The Xoco compiler.
pub mod adopt;
pub mod ast;
pub mod calls;
pub mod check;
pub mod codegen;
pub mod diag;
pub mod driver;
pub mod foreign;
pub mod format;
pub mod header;
pub mod hir;
pub mod ide;
pub mod java;
pub mod json;
pub mod lexer;
pub mod library;
pub mod mend;
pub mod natives;
pub mod own;
pub mod parser;
pub mod statics;
pub mod patterns;
pub mod shop;


/// The guides and example programs, for an editor to show.
pub mod books {
    pub const LEARN: &str = include_str!("../docs/LEARN.md");
    pub const DESIGN: &str = include_str!("../docs/DESIGN.md");
    pub const LIBRARIES: &str = include_str!("../docs/LIBRARIES.md");
    pub const EXAMPLES: &[(&str, &str)] = &[
        ("bank", include_str!("../examples/bank.xoco")),
        ("calculator", include_str!("../examples/calculator.xoco")),
        ("guess", include_str!("../examples/guess.xoco")),
        ("life", include_str!("../examples/life.xoco")),
        ("primes", include_str!("../examples/primes.xoco")),
        ("shapes", include_str!("../examples/shapes.xoco")),
        ("words", include_str!("../examples/words.xoco")),
        ("zoo", include_str!("../examples/zoo.xoco")),
    ];
}

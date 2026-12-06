//! `record(...)` compiles on every public item kind and leaves the item unchanged.

use sc_lint_attributes::sc_lint;

#[sc_lint(record("REQ-STO-0101"))]
pub fn answer() -> u32 {
    42
}

#[sc_lint(record("REQ-STO-0101", "ADR-RUN-0026"))]
pub struct Store(pub u32);

#[sc_lint(record("NFR-PERF-0001",))]
pub enum Mode {
    Fast,
}

#[sc_lint(record("ADR-RUN-0026"))]
pub trait Named {
    fn name(&self) -> &'static str;
}

#[sc_lint(record("REQ-STO-0102"))]
impl Named for Store {
    fn name(&self) -> &'static str {
        "store"
    }
}

#[sc_lint(record("REQ-STO-0103"))]
pub mod nested {
    pub const INNER: u8 = 1;
}

#[sc_lint(record("REQ-STO-0104"))]
pub const LIMIT: usize = 8;

#[sc_lint(record("REQ-STO-0105"))]
pub type Id = u64;

#[sc_lint(boundary.internal_only, record("REQ-STO-0106"))]
pub struct Combined;

#[test]
fn record_items_are_passed_through_unchanged() {
    assert_eq!(answer(), 42);
    assert_eq!(Store(7).0, 7);
    assert!(matches!(Mode::Fast, Mode::Fast));
    assert_eq!(Store(0).name(), "store");
    assert_eq!(nested::INNER, 1);
    assert_eq!(LIMIT, 8);
    let id: Id = 3;
    assert_eq!(id, 3);
    let _ = Combined;
}

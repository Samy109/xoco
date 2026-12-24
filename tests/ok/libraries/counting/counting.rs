pub struct Counter(u32);
impl Drop for Counter { fn drop(&mut self) { println!("[closed at {}]", self.0) } }
pub fn Counter_new(s: u32) -> Counter { Counter(s) }
pub fn Counter_add(this: &mut Counter, by: u32) -> Result<(), Problem> {
    if by % 2 == 1 { return Err(Problem::Odd()) }
    if this.0 + by > 1000 { return Err(Problem::TooBig(1000)) }
    this.0 += by; Ok(())
}
pub fn Counter_total(this: &Counter) -> u32 { this.0 }
pub fn Counter_finish(this: Counter) -> String { format!("ended at {}", this.0) }
pub fn small(n: u8) -> u8 { n }
pub fn crash() { let v: Vec<i32> = vec![]; println!("{}", v[3]) }
pub fn stats(xs: Vec<f32>, m: std::collections::BTreeMap<String, i32>) -> (f32, Vec<String>) { (xs.iter().sum(), m.into_iter().map(|(k, v)| format!("{k}{v}")).collect()) }

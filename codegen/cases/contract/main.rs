#[allow(static_mut_refs)]
fn main() {
    sa::run("A calls B:", &sb::all());
    sb::run("B calls A:", &sa::all());
    let (bad, n) = unsafe { (kinds::BAD.len(), kinds::CHECKED) };
    println!("{n} calls through the shim, {bad} wrong");
    std::process::exit((bad != 0) as i32);
}

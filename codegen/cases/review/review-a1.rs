use std::hint::black_box as bb;
#[no_mangle] #[inline(never)]
pub fn as_bool(x:u8)->u8 {
    if x>1 { 42 } else { let y:bool=unsafe{std::mem::transmute(x)}; bb(y) as u8 }
}
#[no_mangle] #[inline(never)]
pub fn as_char(x:u32)->u32 {
    if x > 127 { x & 0x00ff_ffff } else { bb(unsafe{char::from_u32_unchecked(x)}) as u32 }
}
#[no_mangle] #[inline(never)]
pub fn as_ref(x:*const u8)->u8 {
    if x.is_null() { 10 } else { *bb(unsafe{&*x}) }
}
fn main() {
    for x in [0,1,2,7,128,255] {println!("bool {x} {}",as_bool(bb(x)));}
    println!("char {} ref {}",as_char(bb(0xfedcba98)),as_ref(bb(std::ptr::null())));
    for x in [f64::NAN,f64::INFINITY,f64::NEG_INFINITY,1e40,-1e40,3e38,-3e38,-5.,1e30] {
      let x=bb(x);
      println!("cast {x} {} {} {} {}",x as i128,x as u128,x as i64,x as u64);
    }
    println!("TypeId {:?} {:?}",std::any::TypeId::of::<i32>(),std::any::TypeId::of::<i64>());
}

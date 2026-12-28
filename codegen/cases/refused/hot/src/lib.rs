use std::cmp::Ordering;
/// Small, and called from the loop below: whoever takes it in must not see a broken form.
#[inline]
pub fn mix(x: u64, y: u64) -> u64 {
    if x > y { (x ^ y).rotate_left(7).wrapping_mul(0x9e37_79b9) } else { (x ^ (y >> 3)).wrapping_add(y) }
}
#[inline(never)]
pub fn hot_loop(v: &[u64], rounds: u64) -> u64 {
    let mut s = 1u64;
    for r in 0..rounds {
        for w in v.windows(2) {
            s = mix(s, w[0]).wrapping_add(match w[1] & 7 { 0 => 3, 1 => 9, 2 => r, 3 => 1, 4 => 77, 5 => s >> 9, _ => 5 });
        }
        s ^= v.iter().map(|x| x & 0xff).sum::<u64>();
        // Something for the passes that only look at comparisons, at bytes and at loops that do nothing.
        let (a, b) = (v[r as usize % v.len()], s);
        s = s.wrapping_add(match a.cmp(&b) { Ordering::Less => 11, Ordering::Equal => 5, Ordering::Greater => b & 3 });
        let c = [s as u8, (s >> 8) as u8, (s >> 16) as u8, (s >> 24) as u8];
        s ^= u32::from_le_bytes([c[0], c[1], c[2], c[3]]) as u64;
        s += (if a.max(b) == a { Some(a & 7) } else { None }).is_some() as u64;
        s += [(); 9].iter().zip(&vec![(); a as usize & 15]).all(|(x, y)| x == y) as u64;
    }
    s
}

use miniz_oxide::{deflate::compress_to_vec, inflate::decompress_to_vec};
fn main() {
    let mut x = 1u64;
    for n in 0..400usize {
        let data: Vec<u8> = (0..n * 97)
            .map(|k| {
                x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                if n % 3 == 0 { (x >> 60) as u8 } else if n % 3 == 1 { (k / 9) as u8 } else { b"the quick brown fox"[k % 18 ^ (x >> 62) as usize & 1] }
            })
            .collect();
        for level in [0, 1, 6, 9] {
            assert_eq!(decompress_to_vec(&compress_to_vec(&data, level)).expect("stream"), data);
        }
    }
    println!("right");
}

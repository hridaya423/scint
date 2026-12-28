use std::{collections::{BTreeMap, HashMap}, hint::black_box, time::Instant};

fn rng(s: &mut u64) -> u64 { *s ^= *s << 13; *s ^= *s >> 7; *s ^= *s << 17; *s }

#[inline(never)]
fn k_sum(words: &[u64]) -> f64 {
    (0..4000).map(|_| black_box(&words[..1 << 14]).iter().map(|x| x.wrapping_mul(3) ^ 5).fold(0u64, |a, b| a.wrapping_add(b)) as f64).sum()
}

#[inline(never)]
fn k_nbody() -> f64 {
    let mut p: Vec<[f64; 3]> = (0..40).map(|i| [i as f64, (i * i % 17) as f64, (i % 5) as f64]).collect();
    let mut v = vec![[0f64; 3]; 40];
    for _ in 0..4000 {
        for i in 0..p.len() {
            for j in 0..p.len() {
                if i != j {
                    let d = [p[j][0] - p[i][0], p[j][1] - p[i][1], p[j][2] - p[i][2]];
                    let q = d.iter().map(|x| x * x).sum::<f64>() + 0.1;
                    let k = 1e-3 / (q * q.sqrt());
                    for c in 0..3 { v[i][c] += d[c] * k; }
                }
            }
        }
        for (p, v) in p.iter_mut().zip(&v) {
            for c in 0..3 { p[c] += v[c] * 1e-3; }
        }
    }
    p[3][1]
}

#[inline(never)]
fn k_sort(words: &[u64]) -> f64 {
    (0..6).map(|k| {
        let mut w: Vec<u64> = words.iter().map(|x| x.rotate_left(k)).collect();
        w.sort();
        let mut u = w.clone();
        u.sort_unstable_by_key(|x| x.reverse_bits());
        (w[9] ^ u[9]) as f64
    }).sum()
}

#[inline(never)]
fn k_btree(words: &[u64]) -> f64 {
    (0..4).map(|k| {
        let m: BTreeMap<u64, String> = words[..80000].iter().map(|x| (x ^ k, String::new())).collect();
        m.range(1000..).take(50000).map(|(k, v)| (*k as usize ^ v.len()) as f64).sum::<f64>()
    }).sum()
}

#[inline(never)]
fn k_hash(words: &[u64]) -> f64 {
    let mut m: HashMap<u64, u32> = HashMap::new();
    for _ in 0..6 {
        for x in words {
            *m.entry(x % 50021).or_default() += 1;
        }
    }
    m.values().filter(|x| **x % 2 == 0).count() as f64
}

#[inline(never)]
fn k_text(words: &[u64]) -> f64 {
    (0..4).map(|k| {
        let t: String = words[..60000].iter().map(|x| format!("{} ", (x >> 20) + k)).collect();
        t.split_whitespace().filter_map(|w| w.parse::<u64>().ok()).filter(|x| x % 3 == 0).map(|x| x as f64).sum::<f64>()
            + t.chars().rev().filter(|c| c.is_ascii_digit()).count() as f64
    }).sum()
}

fn main() {
    let mut s = 88172645463325252u64;
    let words: Vec<u64> = (0..1 << 18).map(|_| rng(&mut s)).collect();
    let cases: [(&str, fn(&[u64]) -> f64); 6] = [
        ("sum", k_sum),
        ("nbody", |_| k_nbody()),
        ("sort", k_sort),
        ("btree", k_btree),
        ("hash", k_hash),
        ("text", k_text),
    ];
    for (name, f) in cases {
        let t = Instant::now();
        let r = f(&words);
        println!("{name:6} {:7.1} ms  res={r:e}", t.elapsed().as_secs_f64() * 1000.0);
    }
}

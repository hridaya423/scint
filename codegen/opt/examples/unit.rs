//! unit DUMP OUT: optimizes every unit of a dump and writes it as text again. The dump names no linkage: all functions stay.
use form::Body;
use opt::inline::Wish;
use opt::unit::{Count, Func, Limits};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    std::fs::create_dir_all(&a[2]).unwrap();
    let files: Vec<_> = std::fs::read_dir(&a[1]).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "form")).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let all = std::sync::Mutex::new((0, Count::default(), 0));
    std::thread::scope(|s| {
        for _ in 0..std::env::var("THREADS").map_or(8, |t| t.parse().unwrap()) {
            s.spawn(|| {
                while let Some(p) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                    let (n, c, w) = one(p, &std::path::Path::new(&a[2]).join(p.file_name().unwrap()));
                    let mut t = all.lock().unwrap();
                    t.0 += n;
                    t.2 += w;
                    let t = &mut t.1;
                    (t.before, t.after, t.inlined) = (t.before + c.before, t.after + c.after, t.inlined + c.inlined);
                    t.failed += c.failed;
                    (t.thread_ns, t.walk_ns, t.inline_ns, t.slots_ns, t.scan_ns) = (t.thread_ns + c.thread_ns, t.walk_ns + c.walk_ns, t.inline_ns + c.inline_ns, t.slots_ns + c.slots_ns, t.scan_ns + c.scan_ns);
                }
            });
        }
    });
    let all = all.into_inner().unwrap();
    println!("{all:?}");
    assert_eq!((all.1.failed, all.2), (0, 0), "a pass panicked or left a wrong body");
}
fn one(from: &std::path::Path, to: &std::path::Path) -> (usize, Count, usize) {
    let text = std::fs::read_to_string(from).unwrap();
    let (mut out, mut funcs, mut symbols) = (String::new(), vec![], 0);
    let (mut quiet, mut data) = (vec![], vec![]);
    let mut o = opt::Opt::default();
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        if let Some(k) = l.strip_prefix("function ") {
            let body: Vec<&str> = lines.by_ref().take_while(|l| *l != "end").collect();
            funcs.push(Func { sym: k.parse().unwrap(), body: form::text::read(&body.join("\n")).unwrap(), wish: Wish::None, exact: true, hidden: false, own: Default::default() });
        } else {
            if let Some(s) = l.strip_prefix("symbol ") {
                let name = s.rsplit(' ').next().unwrap();
                quiet.push(name.starts_with('.'));
                if s.starts_with("weak") {
                    std::sync::Arc::make_mut(&mut o.walk.data).weak(symbols as u32);
                }
                if matches!(name, "memcmp" | "bcmp") {
                    std::sync::Arc::make_mut(&mut o.walk.data).compares(symbols as u32);
                }
                symbols += 1;
            }
            // The dump does not say what may be written; private names are constants.
            if let Some(d) = l.strip_prefix("data ") {
                let mut w = d.splitn(3, ' ');
                let k: usize = w.next().unwrap().parse().unwrap();
                let hex = w.next().unwrap().trim_start_matches('-');
                let bytes: Vec<u8> = (0..hex.len() / 2).map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap()).collect();
                let places: Vec<(u32, u32, i64)> = (w.next().unwrap_or("").split(',').filter(|p| !p.is_empty()))
                    .map(|p| {
                        let q: Vec<&str> = p.split(':').collect();
                        (q[0].parse().unwrap(), q[1].parse().unwrap(), q[2].parse().unwrap())
                    })
                    .collect();
                data.push((k, bytes, places));
            }
            out += l;
            out.push('\n');
        }
    }
    let good: Vec<bool> = funcs.iter().map(|f| form::verify::verify_final(&f.body).is_ok()).collect();
    let before: Vec<Body> = if std::env::var_os("SHOW").is_some() { funcs.iter().map(|f| f.body.clone()).collect() } else { vec![] };
    for (k, bytes, places) in &data {
        if quiet[*k] {
            std::sync::Arc::make_mut(&mut o.walk.data).add(*k as u32, bytes, places, 16);
        }
    }
    // The dump holds only the numbers of its places, so none of them was inlined before.
    let most = |n: &mut dyn Iterator<Item = u32>| vec![0; n.max().map_or(0, |n| n as usize + 1)];
    let places = most(&mut funcs.iter().flat_map(|f| f.body.place.iter().copied()));
    let watched = most(&mut funcs.iter().flat_map(|f| f.body.insts.iter().filter(|i| i.op == form::Op::Watch).map(|i| i.c)));
    let known = opt::origin::Known { places: &places, watched: &watched };
    // More rounds only for a profiler.
    for _ in 1..std::env::var("ROUNDS").map_or(1, |t| t.parse().unwrap()) {
        let mut again: Vec<Func> = funcs.iter().map(|f| Func { body: f.body.clone(), own: Default::default(), ..*f }).collect();
        opt::unit::run(&mut o, &mut again, symbols, &[], &Limits::default(), &mut opt::team::Fixed::new(std::env::var("INNER").map_or(0, |t| t.parse::<usize>().unwrap() - 1)), known);
    }
    let (_, n) = opt::unit::run(&mut o, &mut funcs, symbols, &[], &Limits::default(), &mut opt::team::Fixed::new(std::env::var("INNER").map_or(0, |t| t.parse::<usize>().unwrap() - 1)), known);
    let mut spare = Body::default();
    if std::env::var_os("NOPICK").is_none() {
        funcs.iter_mut().for_each(|f| _ = opt::pick::picks(&mut f.body, &mut spare));
    }
    let mut wide = opt::wide::Wide::default();
    funcs.iter_mut().for_each(|f| _ = wide.run(&mut f.body, &mut spare));
    funcs.iter_mut().for_each(|f| opt::share::share(&mut f.body));
    let mut wrong = 0;
    let all_good = good.iter().all(|g| *g);
    for (k, f) in funcs.iter().enumerate() {
        if let Err(e) = form::verify::verify_final(&f.body)
            && all_good
        {
            wrong += 1;
            eprintln!("{} function {}: {e}", from.display(), f.sym);
            if let Some(b) = before.get(k) {
                eprintln!("{}\n====\n{}", form::text::write(b), form::text::write(&f.body));
            }
        }
        out += &format!("function {}\n{}end\n", f.sym, form::text::write(&f.body));
    }
    std::fs::write(to, out).unwrap();
    (funcs.len(), n, wrong)
}

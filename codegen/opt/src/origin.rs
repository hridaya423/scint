//! Where inlined code came from. `Body::place` and `Op::Watch` hold numbers that mean something only to the caller of the optimizer.
//! A call replaced by the callee's code needs new ones: the same place, but reached through the call. A debugger and a backtrace
//! show the callee as a frame of its own.

/// By place and by watch of the caller: the place of the call that it was inlined at already, or 0. Place 0 is unknown.
#[derive(Clone, Copy, Default)]
pub struct Known<'a> {
    pub places: &'a [u32],
    pub watched: &'a [u32],
}
/// The new numbers of one function, which start behind the known ones: (known place or watch, place of the call).
/// Every function has a list of its own, so that numbers do not depend on what other threads do.
#[derive(Clone, Default, Debug)]
pub struct Own {
    /// Callers know what the body does with its arguments. Whoever changes it may not write to one that it only read.
    pub told: bool,
    pub places: Vec<(u32, u32)>,
    pub watched: Vec<(u32, u32)>,
}

/// New numbers while one call is replaced.
#[derive(Default)]
pub struct Map {
    to: Vec<u32>,
    touched: Vec<u32>,
}
impl Map {
    pub fn clear(&mut self) {
        self.touched.drain(..).for_each(|p| self.to[p as usize] = 0);
    }
    /// The number in `own` for place `p` of a function with the list `from`, called at `site`.
    pub fn place(&mut self, known: Known, from: &Own, own: &mut Own, p: u32, site: u32) -> u32 {
        // A caller without places is unknown to the debugger, so what it takes in is too. Such is C's `main`, as in stock.
        if p == 0 || site == 0 {
            return site;
        }
        let n = known.places.len();
        let k = p as usize;
        if self.to.len() <= k {
            self.to.resize(n + from.places.len(), 0);
        }
        if self.to[k] == 0 {
            let (first, up) = if k < n { (p, known.places[k]) } else { from.places[k - n] };
            let at = self.place(known, from, own, up, site);
            own.places.push((first, at));
            self.to[k] = (n + own.places.len()) as u32 - 1;
            self.touched.push(p);
        }
        self.to[k]
    }
    pub fn watch(&mut self, known: Known, from: &Own, own: &mut Own, w: u32, site: u32) -> u32 {
        let n = known.watched.len();
        let (first, up) = if (w as usize) < n { (w, known.watched[w as usize]) } else { from.watched[w as usize - n] };
        let at = self.place(known, from, own, up, site);
        own.watched.push((first, at));
        (n + own.watched.len()) as u32 - 1
    }
}

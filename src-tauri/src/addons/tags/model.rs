//! The calculation of the tagger: a ViT-B/16 (WD ViT tagger v3), worked out
//! on the original model.onnx with the `gemm` crate for the products of the
//! matrices. The file is pinned by its SHA-256, so the place of each tensor in
//! it is compiled in (offsets.rs) and no ONNX is read.
//!
//! In: 448 x 448 pixels of three bytes, red first. Out: one score from 0 to 1
//! for each of the model's tags. What becomes of them is filter.rs's alone.

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use gemm::{gemm, Parallelism};

use super::filter::OUTPUTS;
use super::offsets::{LENGTH, TENSORS};

/// The sizes of the net. `tokens` and `width` are multiples of 16, which the
/// loops below take at a time.
#[derive(Debug, Clone, Copy)]
struct Shape {
    /// Patches in a row of the picture, and the pixels in a row of a patch.
    side: usize,
    patch: usize,
    width: usize,
    heads: usize,
    hidden: usize,
    layers: usize,
    outputs: usize,
}

const WD_VIT: Shape = Shape {
    side: 28,
    patch: 16,
    width: 768,
    heads: 12,
    hidden: 3072,
    layers: 12,
    outputs: OUTPUTS,
};

impl Shape {
    fn tokens(self) -> usize {
        self.side * self.side
    }

    /// The numbers of one patch.
    fn input(self) -> usize {
        3 * self.patch * self.patch
    }

    /// The bytes of a picture.
    fn pixels(self) -> usize {
        3 * self.tokens() * self.patch * self.patch
    }

    /// How many numbers each tensor has, in the order they are used.
    fn sizes(self) -> Vec<usize> {
        let (w, m) = (self.width, self.hidden);
        let mut sizes = vec![self.input() * w, w, self.tokens() * w];
        for _ in 0..self.layers {
            sizes.extend([w, w, 3 * w * w, 3 * w, w * w, w]);
            sizes.extend([w, w, w * m, m, m * w, w]);
        }
        sizes.extend([w, w, self.outputs * w, self.outputs]);
        sizes
    }
}

/// The weights, once in memory until this is dropped.
pub struct Model {
    shape: Shape,
    weights: Vec<f32>,
    /// The processor has the wide instructions the loops are built for too.
    wide: bool,
}

fn wrong(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, what)
}

impl Model {
    /// Reads the weights from the model's file, which was verified before.
    pub fn open(path: &Path) -> Result<Model> {
        Self::open_unless(path, &AtomicBool::new(false))
    }

    /// `open`, given up as soon as `stop` is set.
    pub(super) fn open_unless(path: &Path, stop: &AtomicBool) -> Result<Model> {
        let file = File::open(path)?;
        let length = file.metadata().map_or(0, |m| m.len());
        if length != LENGTH {
            return Err(wrong("the model does not have its length"));
        }
        Self::read(file, length, WD_VIT, &TENSORS, stop)
    }

    /// Reads the tensors at `places` (byte and count) out of `length` bytes.
    fn read(
        mut from: impl Read + Seek,
        length: u64,
        shape: Shape,
        places: &[(u64, usize)],
        stop: &AtomicBool,
    ) -> Result<Model> {
        let sizes = shape.sizes();
        if places.len() != sizes.len() {
            return Err(wrong("tensors are missing"));
        }
        // Every place is looked at before anything is read or made room for.
        for (&(at, count), &size) in places.iter().zip(&sizes) {
            let end = at.checked_add(4 * count as u64);
            if count != size || end.is_none_or(|end| end > length) {
                return Err(wrong("a tensor is not where it should be"));
            }
        }
        let mut weights = Vec::new();
        weights
            .try_reserve_exact(sizes.iter().sum())
            .map_err(|_| Error::from(ErrorKind::OutOfMemory))?;
        let mut buffer = vec![0u8; 64 * 1024];
        for &(at, count) in places {
            if stop.load(Ordering::Relaxed) {
                return Err(ErrorKind::Interrupted.into());
            }
            from.seek(SeekFrom::Start(at))?;
            let mut left = 4 * count;
            while left > 0 {
                let part = &mut buffer[..left.min(64 * 1024)];
                from.read_exact(part)?;
                let (numbers, _) = part.as_chunks();
                weights.extend(numbers.iter().map(|b| f32::from_le_bytes(*b)));
                left -= part.len();
            }
        }
        Ok(Model {
            shape,
            weights,
            wide: wide_instructions(),
        })
    }

    /// The scores of a picture, on at most `threads` threads of the pool this
    /// is called in. Nothing for a picture that does not have the size.
    pub fn scores(&self, rgb: &[u8], threads: usize) -> Vec<f32> {
        let never = AtomicBool::new(false);
        self.scores_unless(rgb, threads, &never).unwrap_or_default()
    }

    /// `scores`, or none when `stop` was set: it is looked at between blocks.
    pub(super) fn scores_unless(
        &self,
        rgb: &[u8],
        threads: usize,
        stop: &AtomicBool,
    ) -> Option<Vec<f32>> {
        let s = self.shape;
        if rgb.len() != s.pixels() {
            return Some(Vec::new());
        }
        let par = match threads {
            0 | 1 => Parallelism::None,
            n => Parallelism::Rayon(n),
        };
        let (t, w, m, head) = (s.tokens(), s.width, s.hidden, s.width / s.heads);
        let mut weights = Weights(&self.weights);

        // Each patch: its blue, then green, then red, from -1 to 1.
        let row = s.side * s.patch;
        let mut patches = vec![0f32; t * s.input()];
        for (token, patch) in patches.chunks_exact_mut(s.input()).enumerate() {
            let (top, left) = (token / s.side * s.patch, token % s.side * s.patch);
            for (channel, plane) in patch.chunks_exact_mut(s.patch * s.patch).enumerate() {
                for (i, value) in plane.iter_mut().enumerate() {
                    let at = ((top + i / s.patch) * row + left + i % s.patch) * 3;
                    *value = f32::from(rgb[at + 2 - channel]) / 127.5 - 1.0;
                }
            }
        }
        // (The first weights have a row for each number they give.)
        let mut x = vec![0f32; t * w];
        let embed = weights.take(s.input() * w);
        mul(
            &mut x,
            &patches,
            (embed, s.input(), 1),
            [t, s.input(), w],
            par,
        );
        add(&mut x, weights.take(w));
        add(&mut x, weights.take(t * w));

        let mut n = vec![0f32; t * w];
        let mut qkv = vec![0f32; t * 3 * w];
        let mut y = vec![0f32; t * w];
        let mut attention = vec![0f32; t * t];
        let mut f = vec![0f32; t * m];
        let scale = 1.0 / (head as f32).sqrt();
        for _ in 0..s.layers {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            let (g, b) = (weights.take(w), weights.take(w));
            norm_w(self.wide, &mut n, &x, g, b);
            let layer = weights.take(3 * w * w);
            mul(&mut qkv, &n, (layer, 1, 3 * w), [t, w, 3 * w], par);
            add(&mut qkv, weights.take(3 * w));
            for h in 0..s.heads {
                let (q, k, v) = (h * head, w + h * head, 2 * w + h * head);
                // (Queries, keys and values of one head lie side by side.)
                let keys = (&qkv[k..], 3 * w, 1);
                mul_from(
                    &mut attention,
                    t,
                    (&qkv[q..], 1, 3 * w),
                    keys,
                    [t, head, t],
                    scale,
                    par,
                );
                soft_w(self.wide, &mut attention, t);
                let values = (&qkv[v..], 1, 3 * w);
                mul_from(
                    &mut y[h * head..],
                    w,
                    (&attention, 1, t),
                    values,
                    [t, t, head],
                    1.0,
                    par,
                );
            }
            let layer = weights.take(w * w);
            mul(&mut n, &y, (layer, 1, w), [t, w, w], par);
            add(&mut n, weights.take(w));
            add(&mut x, &n);
            let (g, b) = (weights.take(w), weights.take(w));
            norm_w(self.wide, &mut n, &x, g, b);
            let layer = weights.take(w * m);
            mul(&mut f, &n, (layer, 1, m), [t, w, m], par);
            add(&mut f, weights.take(m));
            gelu_w(self.wide, &mut f);
            let layer = weights.take(m * w);
            mul(&mut y, &f, (layer, 1, w), [t, m, w], par);
            add(&mut y, weights.take(w));
            add(&mut x, &y);
        }
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let (g, b) = (weights.take(w), weights.take(w));
        norm_w(self.wide, &mut n, &x, g, b);
        let mut mean = vec![0f32; w];
        for token in n.chunks_exact(w) {
            for (sum, value) in mean.iter_mut().zip(token) {
                *sum += value / t as f32;
            }
        }
        let head = weights.take(s.outputs * w);
        let bias = weights.take(s.outputs);
        let score = |(row, bias): (&[f32], &f32)| {
            let sum: f32 = row.iter().zip(&mean).map(|(a, b)| a * b).sum::<f32>() + bias;
            1.0 / (1.0 + (-sum).exp())
        };
        Some(head.chunks_exact(w).zip(bias).map(score).collect())
    }
}

/// The weights not used yet. (Their sizes were checked when they were read.)
struct Weights<'a>(&'a [f32]);

impl<'a> Weights<'a> {
    fn take(&mut self, count: usize) -> &'a [f32] {
        let (now, later) = self.0.split_at(count);
        self.0 = later;
        now
    }
}

/// A matrix in a slice: its numbers, the step from one column to the next and
/// from one row to the next.
type Matrix<'a> = (&'a [f32], usize, usize);

/// `c = a b` for an `m x k` matrix `a` in rows, `b` of `k x n`, `c` in rows.
fn mul(c: &mut [f32], a: &[f32], b: Matrix, size: [usize; 3], par: Parallelism) {
    let [_, k, n] = size;
    mul_from(c, n, (a, 1, k), b, size, 1.0, par);
}

/// `c = scale a b` for `a` of `m x k` and `b` of `k x n`; the rows of `c`
/// lie `c_row` apart.
fn mul_from(
    c: &mut [f32],
    c_row: usize,
    (a, a_column, a_row): Matrix,
    (b, b_column, b_row): Matrix,
    [m, k, n]: [usize; 3],
    scale: f32,
    par: Parallelism,
) {
    // The last number each matrix has to hold.
    assert!(c.len() > (m - 1) * c_row + n - 1);
    assert!(a.len() > (m - 1) * a_row + (k - 1) * a_column);
    assert!(b.len() > (k - 1) * b_row + (n - 1) * b_column);
    // SAFETY: every number gemm reaches is inside its slice, as asserted, and
    // c is not one of the others.
    unsafe {
        gemm(
            m,
            n,
            k,
            c.as_mut_ptr(),
            1,
            c_row as isize,
            false,
            a.as_ptr(),
            a_column as isize,
            a_row as isize,
            b.as_ptr(),
            b_column as isize,
            b_row as isize,
            0.0,
            scale,
            false,
            false,
            false,
            par,
        )
    }
}

/// Adds `b` to every row of `x` as long as it.
fn add(x: &mut [f32], b: &[f32]) {
    for row in x.chunks_exact_mut(b.len()) {
        for (value, b) in row.iter_mut().zip(b) {
            *value += b;
        }
    }
}

/// e to the x, close enough for f32 and in a form the compiler can widen.
#[inline(always)]
fn exp(x: f32) -> f32 {
    let x = x.clamp(-87.0, 88.0);
    // (Adding 1.5 * 2^23 and taking it away rounds to a whole number.)
    let n = (x * std::f32::consts::LOG2_E + 12_582_912.0) - 12_582_912.0;
    let r = (x - n * 0.693_359_4) - n * -2.121_944_4e-4;
    let p = 1.987_569_1e-4;
    let p = p * r + 1.398_199_9e-3;
    let p = p * r + 8.333_452e-3;
    let p = p * r + 4.166_579_6e-2;
    let p = p * r + 1.666_666_6e-1;
    let p = p * r + 0.5;
    let y = p * r * r + r + 1.0;
    f32::from_bits(((n as i32 + 127) << 23) as u32) * y
}

/// Softmax of every row.
#[inline(always)]
fn soft(rows: &mut [f32], width: usize) {
    for row in rows.chunks_exact_mut(width) {
        let mut top = [f32::MIN; 16];
        for part in row.as_chunks::<16>().0 {
            for i in 0..16 {
                top[i] = if part[i] > top[i] { part[i] } else { top[i] };
            }
        }
        let top = top.iter().copied().fold(f32::MIN, f32::max);
        let mut sum = [0f32; 16];
        for part in row.as_chunks_mut::<16>().0 {
            for i in 0..16 {
                part[i] = exp(part[i] - top);
                sum[i] += part[i];
            }
        }
        let by = 1.0 / sum.iter().sum::<f32>();
        for value in row {
            *value *= by;
        }
    }
}

/// GELU, in the form with tanh the model was trained with.
#[inline(always)]
fn gelu(values: &mut [f32]) {
    for value in values {
        let x = *value;
        let tanh = 1.0 - 2.0 / (exp(2.0 * 0.797_884_6 * (x + 0.044_715 * x * x * x)) + 1.0);
        *value = 0.5 * x * (1.0 + tanh);
    }
}

/// Layer normalization of every row, with its gain and bias.
#[inline(always)]
fn norm(out: &mut [f32], x: &[f32], gain: &[f32], bias: &[f32]) {
    let width = gain.len();
    for (out, x) in out.chunks_exact_mut(width).zip(x.chunks_exact(width)) {
        let mut sum = [0f32; 16];
        for part in x.as_chunks::<16>().0 {
            for i in 0..16 {
                sum[i] += part[i];
            }
        }
        let mean = sum.iter().sum::<f32>() / width as f32;
        let mut sum = [0f32; 16];
        for part in x.as_chunks::<16>().0 {
            for i in 0..16 {
                let d = part[i] - mean;
                sum[i] += d * d;
            }
        }
        let by = 1.0 / (sum.iter().sum::<f32>() / width as f32 + 1e-6).sqrt();
        for i in 0..width {
            out[i] = (x[i] - mean) * by * gain[i] + bias[i];
        }
    }
}

#[cfg(target_arch = "x86_64")]
fn wide_instructions() -> bool {
    is_x86_feature_detected!("avx2") && is_x86_feature_detected!("fma")
}

#[cfg(not(target_arch = "x86_64"))]
fn wide_instructions() -> bool {
    false
}

/// The three loops above that take most of the time, written out for eight
/// numbers at once. (The app is built for size, at which the compiler widens
/// no loop by itself.) They add up in the same order, so they give the same
/// numbers to the last bit.
#[cfg(target_arch = "x86_64")]
mod avx2 {
    use std::arch::x86_64::*;

    /// (Only where the processor has AVX2, as for all of these.)
    #[target_feature(enable = "avx2")]
    fn load(part: &[f32; 8]) -> __m256 {
        // SAFETY: eight numbers are there.
        unsafe { _mm256_loadu_ps(part.as_ptr()) }
    }

    #[target_feature(enable = "avx2")]
    fn store(part: &mut [f32; 8], value: __m256) {
        // SAFETY: there is room for eight numbers.
        unsafe { _mm256_storeu_ps(part.as_mut_ptr(), value) }
    }

    /// The sixteen sums of two registers, added in their order.
    #[target_feature(enable = "avx2")]
    fn total(low: __m256, high: __m256) -> f32 {
        let mut lanes = [[0f32; 8]; 2];
        store(&mut lanes[0], low);
        store(&mut lanes[1], high);
        lanes.as_flattened().iter().sum()
    }

    /// `super::exp`.
    #[target_feature(enable = "avx2")]
    fn exp(x: __m256) -> __m256 {
        let all = _mm256_set1_ps;
        let times = _mm256_mul_ps;
        let plus = _mm256_add_ps;
        let less = _mm256_sub_ps;
        let x = _mm256_min_ps(_mm256_max_ps(x, all(-87.0)), all(88.0));
        let n = plus(times(x, all(std::f32::consts::LOG2_E)), all(12_582_912.0));
        let n = less(n, all(12_582_912.0));
        let r = less(x, times(n, all(0.693_359_4)));
        let r = less(r, times(n, all(-2.121_944_4e-4)));
        let p = all(1.987_569_1e-4);
        let p = plus(times(p, r), all(1.398_199_9e-3));
        let p = plus(times(p, r), all(8.333_452e-3));
        let p = plus(times(p, r), all(4.166_579_6e-2));
        let p = plus(times(p, r), all(1.666_666_6e-1));
        let p = plus(times(p, r), all(0.5));
        let y = plus(plus(times(times(p, r), r), r), all(1.0));
        let power = _mm256_add_epi32(_mm256_cvttps_epi32(n), _mm256_set1_epi32(127));
        times(_mm256_castsi256_ps(_mm256_slli_epi32::<23>(power)), y)
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn soft(rows: &mut [f32], width: usize) {
        for row in rows.chunks_exact_mut(width) {
            let mut top = _mm256_set1_ps(f32::MIN);
            for part in row.as_chunks().0 {
                top = _mm256_max_ps(load(part), top);
            }
            let mut lanes = [0f32; 8];
            store(&mut lanes, top);
            let top = _mm256_set1_ps(lanes.iter().copied().fold(f32::MIN, f32::max));
            let (mut low, mut high) = (_mm256_setzero_ps(), _mm256_setzero_ps());
            // (Sixteen at a time, as two eights.)
            for [first, second] in row.as_chunks_mut().0.as_chunks_mut().0 {
                let a = exp(_mm256_sub_ps(load(first), top));
                let b = exp(_mm256_sub_ps(load(second), top));
                store(first, a);
                store(second, b);
                low = _mm256_add_ps(low, a);
                high = _mm256_add_ps(high, b);
            }
            let by = _mm256_set1_ps(1.0 / total(low, high));
            for part in row.as_chunks_mut().0 {
                let value = _mm256_mul_ps(load(part), by);
                store(part, value);
            }
        }
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn gelu(values: &mut [f32]) {
        let all = _mm256_set1_ps;
        let times = _mm256_mul_ps;
        let plus = _mm256_add_ps;
        let (parts, rest) = values.as_chunks_mut();
        for part in parts {
            let x = load(part);
            let cube = times(times(times(all(0.044_715), x), x), x);
            let e = exp(times(all(2.0 * 0.797_884_6), plus(x, cube)));
            let tanh = _mm256_sub_ps(all(1.0), _mm256_div_ps(all(2.0), plus(e, all(1.0))));
            store(part, times(times(all(0.5), x), plus(all(1.0), tanh)));
        }
        super::gelu(rest);
    }

    #[target_feature(enable = "avx2")]
    pub(super) fn norm(out: &mut [f32], x: &[f32], gain: &[f32], bias: &[f32]) {
        let width = gain.len();
        for (out, x) in out.chunks_exact_mut(width).zip(x.chunks_exact(width)) {
            let (mut low, mut high) = (_mm256_setzero_ps(), _mm256_setzero_ps());
            for [first, second] in x.as_chunks().0.as_chunks().0 {
                low = _mm256_add_ps(low, load(first));
                high = _mm256_add_ps(high, load(second));
            }
            let mean = total(low, high) / width as f32;
            let mean = _mm256_set1_ps(mean);
            let (mut low, mut high) = (_mm256_setzero_ps(), _mm256_setzero_ps());
            for [first, second] in x.as_chunks().0.as_chunks().0 {
                let a = _mm256_sub_ps(load(first), mean);
                let b = _mm256_sub_ps(load(second), mean);
                low = _mm256_add_ps(low, _mm256_mul_ps(a, a));
                high = _mm256_add_ps(high, _mm256_mul_ps(b, b));
            }
            let by = 1.0 / (total(low, high) / width as f32 + 1e-6).sqrt();
            let by = _mm256_set1_ps(by);
            let parts = out.as_chunks_mut().0.iter_mut().zip(x.as_chunks().0);
            let factors = gain.as_chunks().0.iter().zip(bias.as_chunks().0);
            for ((out, x), (gain, bias)) in parts.zip(factors) {
                let value = _mm256_mul_ps(_mm256_sub_ps(load(x), mean), by);
                let value = _mm256_add_ps(_mm256_mul_ps(value, load(gain)), load(bias));
                store(out, value);
            }
        }
    }
}

/// A loop as written here, or as written out for processors with AVX2.
macro_rules! wide {
    ($name:ident, $of:ident, $avx2:ident, ($($a:ident: $t:ty),*)) => {
        fn $name(wide: bool, $($a: $t),*) {
            #[cfg(target_arch = "x86_64")]
            if wide {
                // SAFETY: `wide` says the processor has what it needs.
                return unsafe { avx2::$avx2($($a),*) };
            }
            let _ = wide;
            $of($($a),*)
        }
    };
}

wide!(soft_w, soft, soft, (rows: &mut [f32], width: usize));
wide!(gelu_w, gelu, gelu, (values: &mut [f32]));
wide!(norm_w, norm, norm, (out: &mut [f32], x: &[f32], gain: &[f32], bias: &[f32]));

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const TINY: Shape = Shape {
        side: 4,
        patch: 2,
        width: 32,
        heads: 2,
        hidden: 48,
        layers: 2,
        outputs: 5,
    };

    /// Numbers that look like nothing, and are the same every time.
    fn numbers(count: usize) -> Vec<f32> {
        let mut seed = 7u64;
        let next = move |_| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 40) as f32 / 16_777_216.0 - 0.5
        };
        (0..count).map(next).collect()
    }

    /// A made-up model file: the tensors with a few bytes between them, so
    /// that none begins where a number could.
    fn file(shape: Shape) -> (Vec<u8>, Vec<(u64, usize)>) {
        let mut bytes = vec![0u8; 3];
        let mut places = Vec::new();
        let all = numbers(shape.sizes().iter().sum());
        let mut left = all.as_slice();
        for size in shape.sizes() {
            let (now, later) = left.split_at(size);
            left = later;
            places.push((bytes.len() as u64, size));
            bytes.extend(now.iter().flat_map(|v| v.to_le_bytes()));
            bytes.push(9);
        }
        (bytes, places)
    }

    fn tiny() -> Model {
        let (bytes, places) = file(TINY);
        let length = bytes.len() as u64;
        let never = AtomicBool::new(false);
        Model::read(Cursor::new(bytes), length, TINY, &places, &never).unwrap()
    }

    fn picture() -> Vec<u8> {
        (0..TINY.pixels()).map(|i| (i * 37 % 251) as u8).collect()
    }

    /// The same calculation written the plain way, in f64, as the graph of
    /// model.onnx says it: the proof that the fast one is right.
    fn plain(model: &Model, rgb: &[u8]) -> Vec<f64> {
        let s = model.shape;
        let (t, w, m, d) = (s.tokens(), s.width, s.hidden, s.width / s.heads);
        let mut weights = Weights(&model.weights);
        let mut take =
            |n: usize| -> Vec<f64> { weights.take(n).iter().map(|v| f64::from(*v)).collect() };
        let linear = |x: &[Vec<f64>], w: &[f64], b: &[f64]| -> Vec<Vec<f64>> {
            let outputs = b.len();
            let row = |x: &Vec<f64>| {
                let out = |o: usize| {
                    let sum: f64 = x
                        .iter()
                        .enumerate()
                        .map(|(i, v)| v * w[i * outputs + o])
                        .sum();
                    sum + b[o]
                };
                (0..outputs).map(out).collect()
            };
            x.iter().map(row).collect()
        };
        let norm = |x: &[Vec<f64>], g: &[f64], b: &[f64]| -> Vec<Vec<f64>> {
            let row = |x: &Vec<f64>| {
                let mean = x.iter().sum::<f64>() / w as f64;
                let var = x.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / w as f64;
                let by = 1.0 / (var + 1e-6).sqrt();
                (0..w).map(|i| (x[i] - mean) * by * g[i] + b[i]).collect()
            };
            x.iter().map(row).collect()
        };
        let add = |x: &mut Vec<Vec<f64>>, b: &[Vec<f64>]| {
            for (x, b) in x.iter_mut().zip(b) {
                for (v, b) in x.iter_mut().zip(b) {
                    *v += b;
                }
            }
        };

        // The patches, as a convolution: a weight for each output, colour
        // (blue first) and pixel.
        let (embed, bias, places) = (take(s.input() * w), take(w), take(t * w));
        let width = s.side * s.patch;
        let value = |x: usize, y: usize, colour: usize| {
            f64::from(rgb[(y * width + x) * 3 + 2 - colour]) / 127.5 - 1.0
        };
        let mut x = vec![vec![0.0; w]; t];
        for (token, x) in x.iter_mut().enumerate() {
            let (top, left) = (token / s.side * s.patch, token % s.side * s.patch);
            for (o, x) in x.iter_mut().enumerate() {
                *x = bias[o] + places[token * w + o];
                for colour in 0..3 {
                    for row in 0..s.patch {
                        for column in 0..s.patch {
                            let at = o * s.input() + (colour * s.patch + row) * s.patch + column;
                            *x += embed[at] * value(left + column, top + row, colour);
                        }
                    }
                }
            }
        }
        for _ in 0..s.layers {
            let (g, b) = (take(w), take(w));
            let n = norm(&x, &g, &b);
            let (weight, bias) = (take(3 * w * w), take(3 * w));
            let qkv = linear(&n, &weight, &bias);
            let mut y = vec![vec![0.0; w]; t];
            for h in 0..s.heads {
                for i in 0..t {
                    let score = |j: usize| -> f64 {
                        let product = |e| qkv[i][h * d + e] * qkv[j][w + h * d + e];
                        (0..d).map(product).sum::<f64>() / (d as f64).sqrt()
                    };
                    let scores: Vec<f64> = (0..t).map(score).collect();
                    let top = scores.iter().copied().fold(f64::MIN, f64::max);
                    let e: Vec<f64> = scores.iter().map(|v| (v - top).exp()).collect();
                    let sum: f64 = e.iter().sum();
                    for (j, e) in e.iter().enumerate() {
                        for k in 0..d {
                            y[i][h * d + k] += e / sum * qkv[j][2 * w + h * d + k];
                        }
                    }
                }
            }
            let (weight, bias) = (take(w * w), take(w));
            let out = linear(&y, &weight, &bias);
            add(&mut x, &out);
            let (g, b) = (take(w), take(w));
            let n = norm(&x, &g, &b);
            let (weight, bias) = (take(w * m), take(m));
            let mut f = linear(&n, &weight, &bias);
            for v in f.iter_mut().flatten() {
                let tanh = (0.797_884_6 * (*v + 0.044_715 * v.powi(3))).tanh();
                *v = 0.5 * *v * (1.0 + tanh);
            }
            let (weight, bias) = (take(m * w), take(w));
            let out = linear(&f, &weight, &bias);
            add(&mut x, &out);
        }
        let (g, b) = (take(w), take(w));
        let n = norm(&x, &g, &b);
        let (head, bias) = (take(s.outputs * w), take(s.outputs));
        let score = |o: usize| {
            let mean = |i: usize| n.iter().map(|row| row[i]).sum::<f64>() / t as f64;
            let sum: f64 = (0..w).map(|i| head[o * w + i] * mean(i)).sum::<f64>() + bias[o];
            1.0 / (1.0 + (-sum).exp())
        };
        (0..s.outputs).map(score).collect()
    }

    #[test]
    fn a_made_up_model_is_worked_out_as_written() {
        let mut model = tiny();
        let picture = picture();
        let expected = plain(&model, &picture);
        assert!(
            expected.iter().any(|v| (v - 0.5).abs() > 0.01),
            "{expected:?}"
        );
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        for wide in [model.wide, false] {
            model.wide = wide;
            for threads in [1, 2] {
                let scores = pool.install(|| model.scores(&picture, threads));
                assert_eq!(scores.len(), expected.len());
                for (got, expected) in scores.iter().zip(&expected) {
                    assert!(
                        (f64::from(*got) - expected).abs() < 1e-4,
                        "{got} {expected}"
                    );
                }
            }
        }
    }

    /// Without AVX2 both are the plain loops.
    #[test]
    fn the_wide_loops_give_the_same_numbers() {
        let wide = wide_instructions();
        // Also far out, where the exponential is cut off.
        let values: Vec<f32> = numbers(64 * 40).iter().map(|v| v * 40.0).collect();
        let mut extreme = values.clone();
        extreme[..4].copy_from_slice(&[-500.0, 500.0, 0.0, -0.0]);
        for values in [values, extreme] {
            let (mut a, mut b) = (values.clone(), values.clone());
            soft_w(wide, &mut a, 64);
            soft_w(false, &mut b, 64);
            assert_eq!(a, b);
            let (mut a, mut b) = (values.clone(), values.clone());
            gelu_w(wide, &mut a[..1001]);
            gelu_w(false, &mut b[..1001]);
            assert_eq!(a, b);
            let (mut a, mut b) = (values.clone(), values.clone());
            norm_w(wide, &mut a, &values, &values[..48], &values[48..96]);
            norm_w(false, &mut b, &values, &values[..48], &values[48..96]);
            assert_eq!(a, b);
        }
    }

    #[test]
    fn a_picture_of_another_size_has_no_scores_and_a_stop_ends_it() {
        let model = tiny();
        assert!(model.scores(&[0; 12], 1).is_empty());
        let stop = AtomicBool::new(true);
        assert_eq!(model.scores_unless(&picture(), 1, &stop), None);
        // Set between the last block and the end.
        let mut model = tiny();
        model.shape.layers = 0;
        assert_eq!(model.scores_unless(&picture(), 1, &stop), None);
    }

    #[test]
    fn the_quick_exponential_is_close() {
        for i in -8000..=8000 {
            let x = i as f32 / 100.0;
            let (got, true_value) = (exp(x), x.exp());
            assert!((got - true_value).abs() <= true_value * 1e-6, "{x}: {got}");
        }
    }

    #[test]
    fn a_file_that_is_not_the_model_is_refused() {
        let (bytes, places) = file(TINY);
        let length = bytes.len() as u64;
        let never = AtomicBool::new(false);
        let read = |length: u64, places: &[(u64, usize)], stop: &AtomicBool| {
            let from = Cursor::new(bytes.clone());
            Model::read(from, length, TINY, places, stop).map(|_| ())
        };
        let kind = |r: Result<()>| r.unwrap_err().kind();
        assert_eq!(
            kind(read(length, &places[1..], &never)),
            ErrorKind::InvalidData
        );
        // A wrong count, a place past the end and one past all numbers.
        for (at, count) in [
            (places[0].0, 1),
            (length - 4, places[0].1),
            (u64::MAX, places[0].1),
        ] {
            let mut wrong = places.clone();
            wrong[0] = (at, count);
            assert_eq!(kind(read(length, &wrong, &never)), ErrorKind::InvalidData);
        }
        // Shorter than it says it is.
        let mut late = places.clone();
        late.last_mut().unwrap().0 = length;
        assert_eq!(
            kind(read(length + 100, &late, &never)),
            ErrorKind::UnexpectedEof
        );
        assert_eq!(
            kind(read(length, &places, &AtomicBool::new(true))),
            ErrorKind::Interrupted
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.onnx");
        assert_eq!(
            Model::open(&path).map(|_| ()).unwrap_err().kind(),
            ErrorKind::NotFound
        );
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            Model::open(&path).map(|_| ()).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn a_file_that_cannot_be_read_or_held_is_an_error() {
        struct NoSeek;
        impl Read for NoSeek {
            fn read(&mut self, _: &mut [u8]) -> Result<usize> {
                Ok(0)
            }
        }
        impl Seek for NoSeek {
            fn seek(&mut self, _: SeekFrom) -> Result<u64> {
                Err(ErrorKind::Unsupported.into())
            }
        }
        let never = AtomicBool::new(false);
        let read = |shape: Shape, places: &[(u64, usize)]| {
            let read = Model::read(NoSeek, u64::MAX, shape, places, &never);
            read.map(|_| ()).unwrap_err().kind()
        };
        let places = |shape: Shape| -> Vec<(u64, usize)> {
            shape.sizes().into_iter().map(|n| (0, n)).collect()
        };
        assert_eq!(read(TINY, &places(TINY)), ErrorKind::Unsupported);
        // Far more than any computer has.
        let mut huge = TINY;
        huge.outputs = 1 << 50;
        assert_eq!(read(huge, &places(huge)), ErrorKind::OutOfMemory);
    }

    #[test]
    fn a_file_of_the_models_length_is_read() {
        // All zeros, so no 378 MB are written: the file is only as long.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.onnx");
        File::create(&path).unwrap().set_len(LENGTH).unwrap();
        let stopped = Model::open_unless(&path, &AtomicBool::new(true));
        assert_eq!(
            stopped.map(|_| ()).unwrap_err().kind(),
            ErrorKind::Interrupted
        );
        // The compiled-in places fit the sizes of the net and the length.
        let sizes = WD_VIT.sizes();
        assert_eq!(sizes.len(), TENSORS.len());
        for (&(at, count), size) in TENSORS.iter().zip(sizes) {
            assert!(count == size && at + 4 * count as u64 <= LENGTH);
        }
    }

    /// The most memory the test has had at once.
    #[cfg(windows)]
    fn peak_memory() -> usize {
        #[repr(C)]
        #[derive(Default)]
        struct Counters {
            size: u32,
            faults: u32,
            peak_working_set: usize,
            rest: [usize; 7],
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentProcess() -> isize;
            fn K32GetProcessMemoryInfo(process: isize, out: *mut Counters, size: u32) -> i32;
        }
        let mut counters = Counters::default();
        let size = std::mem::size_of::<Counters>() as u32;
        // SAFETY: the structure is as large as it is said to be.
        unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
        counters.peak_working_set
    }

    /// The real model against what ONNX Runtime says for 16 pictures.
    ///
    /// PDL_TAGS_DATA=<folder with model.onnx, model.onnx.npy and own/pics.rgb>
    /// cargo test --release real_model -- --ignored --nocapture
    #[test]
    #[ignore = "needs the 378 MB model"]
    fn real_model() {
        let data = std::path::PathBuf::from(std::env::var_os("PDL_TAGS_DATA").unwrap());
        let npy = std::fs::read(data.join("model.onnx.npy")).unwrap();
        let header = 10 + usize::from(u16::from_le_bytes([npy[8], npy[9]]));
        let (numbers, _) = npy[header..].as_chunks();
        let expected: Vec<f32> = numbers.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let pictures = std::fs::read(data.join("own/pics.rgb")).unwrap();
        let start = std::time::Instant::now();
        let model = Model::open(&data.join("model.onnx")).unwrap();
        println!("load {:.2} s", start.elapsed().as_secs_f32());
        let threads = std::env::var("PDL_TAGS_THREADS").map_or(3, |n| n.parse().unwrap());
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap();
        let mut largest = 0f32;
        let mut times = Vec::new();
        for (i, picture) in pictures.chunks_exact(WD_VIT.pixels()).enumerate() {
            let start = std::time::Instant::now();
            let scores = pool.install(|| model.scores(picture, threads));
            times.push(start.elapsed().as_secs_f32());
            let expected = &expected[i * OUTPUTS..][..OUTPUTS];
            for (a, b) in scores.iter().zip(expected) {
                largest = largest.max((a - b).abs());
            }
            let tags = |s: &[f32]| super::super::filter::filter(s);
            assert_eq!(tags(&scores), tags(expected), "picture {i}");
            println!("{i:2}: {:?}", tags(&scores).ids());
        }
        times.sort_by(f32::total_cmp);
        println!(
            "{} pictures, {threads} threads, median {:.2} s, largest difference {largest:e}",
            times.len(),
            times[times.len() / 2]
        );
        #[cfg(windows)]
        println!("peak memory {} MB", peak_memory() >> 20);
        assert!(largest < 1e-4);
    }
}

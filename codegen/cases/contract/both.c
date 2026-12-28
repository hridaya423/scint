// The C side of the contract: the same values as kinds.rs, functions for the Rust side to call, and calls of functions the Rust side gives.
#include <stdint.h>
#include <stdbool.h>
#include <stdarg.h>
#include <string.h>
typedef __int128 i128; typedef unsigned __int128 u128; typedef uint64_t u64; typedef uint32_t u32;
static const u64 LIST[4] = {11, 22, 33, 44};
static inline u64 mix(u64 x) { x *= 0x9E3779B97F4A7C15u; return x << 23 | x >> 41; }
static inline u32 b32(float f) { u32 b; memcpy(&b, &f, 4); return b; }
static inline u64 b64(double f) { u64 b; memcpy(&b, &f, 8); return b; }
static inline float f32(u32 b) { float f; memcpy(&f, &b, 4); return f; }
static inline double f64(u64 b) { double f; memcpy(&f, &b, 8); return f; }
#define SIGNED(s) ((u64)(int64_t)(s) * 3 + ((s) < 0))
#define KIND(N, T, MAKE, SEE) \
  typedef struct { T a; u32 b; } N##_P; typedef struct { u32 a; T b; } N##_Q; \
  static inline T N##_make(u64 x) { return MAKE; } static inline u64 N##_see(T s) { return SEE; } \
  u64 N##_take(T t) { return N##_see(t); } \
  T N##_give(u64 x) { return N##_make(mix(x)); } \
  u64 N##_stack(u64 a, u64 b, u64 c, u64 d, u64 e, u64 f, T x, T y, T z) { return a ^ b << 1 ^ c << 2 ^ d << 3 ^ e << 4 ^ f << 5 ^ N##_see(x) ^ N##_see(y) << 9 ^ N##_see(z) << 18; } \
  u64 N##_floats(double a, double b, double c, double d, double e, double f, double g, double h, T x, T y, T z) { return b64(a + b + c + d + e + f + g + h) ^ N##_see(x) ^ N##_see(y) << 9 ^ N##_see(z) << 18; } \
  u64 N##_pair(N##_P p, N##_Q q) { return (N##_see(p.a) ^ (u64)p.b << 20) ^ (N##_see(q.b) ^ (u64)q.a << 20) << 7; } \
  N##_P N##_first(u64 x) { u64 m = mix(x); return (N##_P){N##_make(m), (u32)(m >> 9)}; } \
  N##_Q N##_second(u64 x) { u64 m = mix(x); return (N##_Q){(u32)(m >> 9), N##_make(m)}; } \
  u64 N##_call_take(u64 (*f)(T), u64 m, u64 x) { return f(N##_make(m)); } \
  u64 N##_call_give(T (*f)(u64), u64 m, u64 x) { return N##_see(f(x)); } \
  u64 N##_call_stack(u64 (*f)(u64, u64, u64, u64, u64, u64, T, T, T), u64 m, u64 x) { return f(x, m, x, m, x, m, N##_make(m), N##_make(m >> 5), N##_make(m)); } \
  u64 N##_call_floats(u64 (*f)(double, double, double, double, double, double, double, double, T, T, T), u64 m, u64 x) { double d = (double)x; return f(d, 1, 2, 3, 4, 5, 6, 7, N##_make(m), N##_make(m >> 5), N##_make(m)); } \
  u64 N##_call_pair(u64 (*f)(N##_P, N##_Q), u64 m, u64 x) { return f((N##_P){N##_make(m), 5}, (N##_Q){(u32)m, N##_make(m >> 5)}); } \
  u64 N##_call_first(N##_P (*f)(u64), u64 m, u64 x) { N##_P r = f(x); return N##_see(r.a) ^ (u64)r.b << 20; } \
  u64 N##_call_second(N##_Q (*f)(u64), u64 m, u64 x) { N##_Q r = f(x); return N##_see(r.b) ^ (u64)r.a << 20; }
KIND(bool, bool, x & 1, (u64)s * 1000 + (s ? 7 : 3) + LIST[s])
KIND(u8, uint8_t, (uint8_t)x, (u64)s * 3 + (s > 100) + LIST[s & 3])
KIND(i8, int8_t, (int8_t)x, SIGNED(s))
KIND(u16, uint16_t, (uint16_t)x, (u64)s * 3 + (s > 1000))
KIND(i16, int16_t, (int16_t)x, SIGNED(s))
KIND(u32, uint32_t, (uint32_t)x, (u64)s * 3 + (s > 1000))
KIND(i32, int32_t, (int32_t)x, SIGNED(s))
KIND(u64, uint64_t, x, s * 3)
KIND(f32, float, f32((u32)x & 0x7f7fffffu), (u64)b32(s) * 3 + (s > 1.0f))
KIND(f64, double, f64(x & 0x7fefffffffffffffu), b64(s) * 3 + (s > 1.0))
KIND(i128, i128, ((i128)x << 40) | 5, (u64)(s >> 64) ^ (u64)s * 3)
KIND(u128, u128, (u128)x | (u128)x << 64, (u64)(s >> 64) ^ (u64)s * 3)
// Each letter says how one argument is read.
u64 many(const char *how, ...) {
  va_list l; va_start(l, how); u64 h = 0;
  for (; *how; how++) { u64 v = 0;
    switch (*how) { case 'b': v = (bool)va_arg(l, int); break; case 'c': v = (u64)(signed char)va_arg(l, int); break; case 'h': v = (unsigned short)va_arg(l, int); break;
      case 'i': v = (u64)va_arg(l, int); break; case 'u': v = va_arg(l, unsigned); break; case 'l': v = va_arg(l, u64); break; case 'd': v = b64(va_arg(l, double)); break; case 'p': v = *va_arg(l, u64 *); break; }
    h = h * 31 + v; }
  va_end(l); return h;
}

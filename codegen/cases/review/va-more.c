#include <stdarg.h>
#include <stdint.h>
#include <string.h>
typedef struct { uint64_t a, b, c; } three;
typedef struct { uint64_t a, b; } two;
typedef struct { double a; uint64_t b; } mixed;
typedef struct { double a, b; } floats;
typedef struct { uint32_t a; uint16_t b; } small;
typedef struct { _Alignas(16) uint64_t a; uint64_t b, c, d; } wide;
/* Reads the arguments that `kinds` names, one letter each, and mixes all their fields into one number. */
uint64_t mix(const char *kinds, ...) {
  va_list l; va_start(l, kinds); uint64_t h = 7;
#define M(x) (h = (h ^ (uint64_t)(x)) * 0x100000001b3u)
  for (; *kinds; kinds++) switch (*kinds) {
    case 'i': M(va_arg(l, int)); break;
    case 'l': M(va_arg(l, uint64_t)); break;
    case 'd': M(va_arg(l, double)); break;
    case 'p': M(*va_arg(l, uint64_t *)); break;
    case '3': { three x = va_arg(l, three); M(x.a); M(x.b); M(x.c); break; }
    case '2': { two x = va_arg(l, two); M(x.a); M(x.b); break; }
    case 'm': { mixed x = va_arg(l, mixed); M(x.a); M(x.b); break; }
    case 'f': { floats x = va_arg(l, floats); M(x.a); M(x.b); break; }
    case 's': { small x = va_arg(l, small); M(x.a); M(x.b); break; }
    case 'w': { wide x = va_arg(l, wide); M(x.a); M(x.b); M(x.c); M(x.d); break; }
  }
  va_end(l); return h;
}

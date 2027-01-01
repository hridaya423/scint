#include <stdint.h>
#include <stdarg.h>

typedef struct { float x, y, z; } Three;
typedef struct { double a, b, c, d; } Four;
typedef struct { uint64_t a, b; } Two;
typedef Four (*Callback)(Three, Four);

Four rotate(Callback call, Three three, Four four) {
    Four t = call(three, four);
    return (Four){t.d, t.a, t.b, t.c};
}

double spilled(double a, double b, double c, double d, double e, double f,
               Three three, double g, Four four) {
    return a + b + c + d + e + f + three.x - three.y + three.z
         + g + four.a + four.b - four.c * four.d;
}

Two words(uint64_t a, uint64_t b, uint64_t c, uint64_t d, uint64_t e, uint64_t f,
          uint64_t g, Two pair, uint32_t after) {
    return (Two){pair.a + a + c + e + g, pair.b + b + d + f + after};
}

double extras(uint8_t tag, double first, ...) {
    va_list list;
    va_start(list, first);
    int x = va_arg(list, int);
    double y = va_arg(list, double);
    uint64_t z = va_arg(list, uint64_t);
    va_end(list);
    return tag + first + x - y + (double)z;
}

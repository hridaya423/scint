#include <stdint.h>

typedef struct { double x, y, z; } Triple;
typedef struct { uint64_t bits; double value; uint32_t tag; } Mixed;
typedef Triple (*Callback)(Mixed, Triple, int8_t, uint16_t);

Mixed roundtrip(Callback call, Triple t, uint64_t a, double b, uint64_t c,
                double d, int8_t e, uint16_t f, uint64_t g, double h, uint64_t i) {
    Mixed input = {a ^ c ^ g ^ i, b + d * h, 0xfeed1234};
    Triple out = call(input, t, e, f);
    Mixed result = {input.bits + (uint64_t)out.z, out.x + out.y, input.tag};
    return result;
}

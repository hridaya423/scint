#include <stdint.h>
#include <stdarg.h>
typedef struct {uint64_t a, b, c;} triple;
uint64_t take(int fixed, ...) {
    va_list ap;
    va_start(ap, fixed);
    triple a = va_arg(ap, triple);
    uint64_t x = va_arg(ap,uint64_t);
    va_end(ap);
    return a.a==11 && a.b==22 && a.c==33 && x==44;
}

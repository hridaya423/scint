#include <assert.h>
#include <stdarg.h>
#include <stdint.h>
#include <string.h>

typedef uint64_t U;
typedef unsigned __int128 Wide;
typedef struct { U first, second, third; } Triple;
extern Triple indirect(U, U, U, U, ...);
extern int relay(char *, const char *, ...);
extern double mixed(int, double, ...);
extern U read_list(va_list);
extern Wide reg_wide(int, ...);
extern Wide split(U, U, U, U, U, ...);
extern Wide stacked(U, U, U, U, U, U, U, double, double, double, double, double, double, double, double, double, ...);

static U from_c(int dummy, ...) {
    va_list args;
    va_start(args, dummy);
    U result = read_list(args);
    va_end(args);
    return result;
}

void exercise(void) {
    char text[128];
    int n = relay(text, "%s %d %.2f %ld %u %d %d", "link", -123, 2.25, 456L, 78u, 0, -5);
    assert(n == (int)strlen(text) && !strcmp(text, "link -123 2.25 456 78 0 -5"));
    double extra = 0.5;
    assert(mixed(1, 1.5, 1UL, 0.25, 2UL, 0.25, 3UL, 0.25, 4UL, 0.25,
                 5UL, 0.25, 6UL, 0.25, 7UL, 0.25, 8UL, 0.25, 9UL, 0.25,
                 10UL, 0.25, 11UL, 0.25, 12UL, 0.25, &extra) == 84.0);
    assert(from_c(0, 17u, (int64_t)-227) == (17UL ^ (U)-227));
    Wide wide = ((Wide)0xa113b1ULL << 71) | 0x81ba;
    Triple result = indirect(1, 2, 3, 4, wide, 87UL, 15UL);
    assert(result.first == (U)wide && result.second == 87 && result.third == 25);
    assert(reg_wide(3, wide, (__float128)12.5, ~wide, 18UL) == (wide ^ ~wide ^ 33));
    assert(split(1, 2, 3, 4, 5, wide, 6UL, 7UL) == (wide ^ 28));
    assert(stacked(1, 2, 3, 4, 5, 6, 7, 1, 2, 3, 4, 5, 6, 7, 8, 9,
                   23, wide, (__float128)17, 19.0) == (wide ^ 132));
}

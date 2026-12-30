#include <assert.h>
#include <pthread.h>
#include <stdint.h>

__thread uint64_t SHARED = 9;
extern uint64_t bump(uint64_t);

static void *run(void *x) {
    uint64_t value = 17, sum = 9;
    assert(SHARED == 9);
    for (int i = 0; i < 10000; i++) {
        value += (uintptr_t)x;
        sum += value;
        assert(bump((uintptr_t)x) == sum && SHARED == sum);
    }
    return 0;
}

int main(void) {
    pthread_t ids[8];
    for (uintptr_t i = 0; i < 8; i++)
        assert(!pthread_create(&ids[i], 0, run, (void *)(i + 1)));
    run(0);
    for (int i = 0; i < 8; i++) assert(!pthread_join(ids[i], 0));
}

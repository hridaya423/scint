extern int PLUG_NUMBER; int plug_exported(int);
int maybe(void) __attribute__((weak));
int c_side(int (*f)(int), int x) { return f(x) + plug_exported(1) + (maybe ? maybe() : 1000); }
int c_reads_ours(void) { return PLUG_NUMBER; }

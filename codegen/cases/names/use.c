#include <stdio.h>
int FN(int); int plug_exported(int);
int main(void) { printf("%d %d\n", FN(10), plug_exported(2)); return 0; }

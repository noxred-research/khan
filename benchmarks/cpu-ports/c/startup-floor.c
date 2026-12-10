/* Process-startup floor: the smallest correct program of the harness (one line of output). */
#include <stdio.h>
int main(void) { return puts("0") < 0 ? 1 : 0; }

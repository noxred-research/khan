/* Same algorithm as khan/collatz-sum.kh: sum of Collatz step counts for 1..=n. */
static int collatz(int start) {
    int steps = 0, v = start;
    while (v != 1) {
        if (v % 2 == 0) v /= 2; else v = v * 3 + 1;
        steps++;
    }
    return steps;
}
int run(int n) {
    int sum = 0;
    for (int i = 1; i <= n; i++) sum += collatz(i);
    return sum;
}

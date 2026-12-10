/* Same algorithm as khan/square-sum.kh: sum of i*i for i in 1..=n, int arithmetic (no signed overflow occurs). */
int run(int n) {
    int sum = 0;
    for (int i = 1; i <= n; i++) sum += i * i;
    return sum;
}

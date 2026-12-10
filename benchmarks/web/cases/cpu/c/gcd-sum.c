/* Same algorithm as khan/gcd-sum.kh: sum of Euclid gcd(i, 12345) for i in 1..=n. */
int run(int n) {
    int sum = 0;
    for (int i = 1; i <= n; i++) {
        int a = i, b = 12345;
        while (b != 0) { int t = a % b; a = b; b = t; }
        sum += a;
    }
    return sum;
}

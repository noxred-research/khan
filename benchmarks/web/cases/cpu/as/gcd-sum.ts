// Same algorithm as khan/gcd-sum.kh: sum of Euclid gcd(i, 12345) for i in 1..=n, i32 arithmetic.
export function run(n: i32): i32 {
  let sum: i32 = 0;
  for (let i: i32 = 1; i <= n; i++) {
    let a: i32 = i, b: i32 = 12345;
    while (b != 0) { const t: i32 = a % b; a = b; b = t; }
    sum += a;
  }
  return sum;
}

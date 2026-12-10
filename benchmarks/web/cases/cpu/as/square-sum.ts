// Same algorithm as khan/square-sum.kh: sum of i*i for i in 1..=n, i32 arithmetic.
export function run(n: i32): i32 {
  let sum: i32 = 0;
  for (let i: i32 = 1; i <= n; i++) sum += i * i;
  return sum;
}

// Same algorithm as khan/collatz-sum.kh: sum of Collatz step counts for 1..=n, i32 arithmetic.
function collatz(start: i32): i32 {
  let steps: i32 = 0, v: i32 = start;
  while (v != 1) {
    if (v % 2 == 0) v /= 2; else v = v * 3 + 1;
    steps++;
  }
  return steps;
}
export function run(n: i32): i32 {
  let sum: i32 = 0;
  for (let i: i32 = 1; i <= n; i++) sum += collatz(i);
  return sum;
}

# Attempt 1: Chrome page starved by synchronous CPU regions (retained, Chrome not admitted)

Protocol digest `b5f37baeedeb91072e11225e971ad72375cfd6d3079d7970b2074eb791a85bcf` (seed 20261116, 60 repetitions,
variance ceiling 0.75, 100 ms region floor, batch ceiling 8,388,608).

- `raw-node.jsonl.gz` (6,315 rows) and `node-report.json`: the Node environment ran to completion and was analyzed under the
  protocol's rules (all 17 series measured, both controls measured). Node does not exercise the defect below. These data are
  retained as an earlier complete Node run of the same measurement design; attempt 2 re-registered and re-ran both
  environments with a changed runner, so the two Node runs are independent replications and neither replaces the other.
- `raw-chrome-failed.jsonl.gz` (143 rows): the Chrome page stopped answering the driver's drain request for 120 s and the
  driver wrote a `page-error` row and exited with status 3. Cause: the runner's CPU regions are synchronous and awaited
  only through microtasks, so the loop-elimination probe (18 arms x 30 repetitions x 2 regions of about 100 ms) and long
  schedule stretches ran as one macrotask of about two minutes during which the page could not serve any CDP request. No
  measurement was wrong; the browser simply could not be drained. Attempt 2 yields to the event loop after every timed
  region (outside the timed region) and otherwise changes nothing in the protocol.

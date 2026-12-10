use super::*;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};

fn n(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).unwrap()
}
fn admitted<T>(result: Result<T, SpawnError<impl Send>>) -> T {
    result.unwrap_or_else(|_| panic!("unexpected admission failure"))
}
fn completed<T: Send>(task: Task<'_, T>) -> T {
    match task.join() {
        TaskOutcome::Completed(value) => value,
        _ => panic!("task did not complete"),
    }
}
fn sent<T>(result: Result<(), SendError<T>>) {
    assert!(result.is_ok(), "unexpected send failure");
}
struct Owner {
    identity: Box<usize>,
    drops: Arc<AtomicUsize>,
}
impl Drop for Owner {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}
fn owner(drops: &Arc<AtomicUsize>, id: usize) -> Owner {
    Owner {
        identity: Box::new(id),
        drops: drops.clone(),
    }
}
fn wait_blocked<T>(channel: &Channel<T>, senders: usize, receivers: usize) {
    let mut gate = lock(&channel.cancellation.signal.cancelled);
    loop {
        let state = lock(&channel.state);
        if state.waiting_senders == senders && state.waiting_receivers == receivers {
            return;
        }
        drop(state);
        gate = channel.blocked.wait(gate).unwrap();
    }
}

#[test]
fn borrowed_inputs_join_and_reuse_bounded_admission() {
    let mut numbers = [2, 3, 5];
    let report = scope(n(1), |tasks| {
        let task = admitted(tasks.spawn(&mut numbers, |input, _| {
            input[0] = 7;
            input.iter().sum::<i32>()
        }));
        let failed = tasks.spawn(Box::new(41), |input, _| input);
        let error = failed.err().unwrap();
        assert!(matches!(error.reason, SpawnFailure::Full));
        assert_eq!(*error.input, 41);
        assert_eq!(completed(task), 15);
        assert_eq!(completed(admitted(tasks.spawn(8, |input, _| input + 1))), 9);
        17
    });
    assert_eq!(report.body.ok(), Some(17));
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(numbers, [7, 3, 5]);
}

#[test]
fn dropped_and_forgotten_handles_join_and_reclaim_results() {
    for forgotten in [false, true] {
        let drops = Arc::new(AtomicUsize::new(0));
        let started = Barrier::new(2);
        let report = scope(n(1), |tasks| {
            let task = admitted(tasks.spawn(owner(&drops, 1), |input, cancellation| {
                started.wait();
                cancellation.wait_cancelled();
                input
            }));
            started.wait();
            if forgotten {
                std::mem::forget(task);
            } else {
                drop(task);
            }
        });
        assert!(report.body.is_ok());
        assert!(!report.cancelled);
        assert_eq!(report.cleanup_panics, 0);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn failed_spawn_preserves_input_and_cancellation_is_cooperative() {
    let drops = Arc::new(AtomicUsize::new(0));
    let report = scope(n(1), |tasks| {
        let cancellation = tasks.cancellation();
        cancellation.cancel();
        let input = owner(&drops, 4);
        let identity = input.identity.as_ref() as *const usize;
        let failed = tasks.spawn(input, |input, _| input).err().unwrap();
        assert!(matches!(failed.reason, SpawnFailure::Cancelled));
        assert_eq!(failed.input.identity.as_ref() as *const usize, identity);
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        drop(failed);
    });
    assert!(report.cancelled);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    let started = Barrier::new(2);
    let release = Barrier::new(2);
    let report = scope(n(1), |tasks| {
        let task = admitted(tasks.spawn(19, |input, _| {
            started.wait();
            release.wait();
            input
        }));
        started.wait();
        tasks.cancellation().cancel();
        release.wait();
        assert_eq!(completed(task), 19); // Request does not overwrite a valid result.
    });
    assert!(report.cancelled);
}

#[test]
fn body_panic_cancels_and_joins_child_without_losing_original_panic() {
    let drops = Arc::new(AtomicUsize::new(0));
    let started = Barrier::new(2);
    let report = scope(n(1), |tasks| {
        drop(admitted(tasks.spawn(
            owner(&drops, 1),
            |input, cancellation| {
                started.wait();
                cancellation.wait_cancelled();
                drop(input);
            },
        )));
        started.wait();
        std::panic::panic_any(77usize);
    });
    assert_eq!(*report.body.err().unwrap().downcast::<usize>().unwrap(), 77);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn joined_and_unjoined_child_panics_are_distinct_and_cancel_siblings() {
    for joined in [false, true] {
        let waiting = Barrier::new(2);
        let report = scope(n(2), |tasks| {
            let sibling = admitted(tasks.spawn((), |_, cancellation| {
                waiting.wait();
                cancellation.wait_cancelled();
                23
            }));
            waiting.wait();
            let failed = admitted(tasks.spawn((), |_, _| std::panic::panic_any(31usize)));
            if joined {
                match failed.join() {
                    TaskOutcome::Panicked(panic) => {
                        assert_eq!(*panic.downcast::<usize>().unwrap(), 31)
                    }
                    _ => panic!("missing panic outcome"),
                }
            } else {
                drop(failed);
            }
            assert_eq!(completed(sibling), 23);
        });
        assert_eq!(report.unjoined_panics, usize::from(!joined));
        assert!(report.cancelled);
    }
}

#[test]
fn teardown_waits_before_discarding_result_joined_by_another_child() {
    let started = Barrier::new(2);
    let consuming = Barrier::new(2);
    let report = scope(n(2), |tasks| {
        let first = admitted(tasks.spawn(37, |input, cancellation| {
            started.wait();
            cancellation.wait_cancelled();
            input
        }));
        started.wait();
        drop(admitted(tasks.spawn(first, |task, _| {
            consuming.wait();
            assert_eq!(completed(task), 37);
        })));
        consuming.wait();
    });
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(report.cleanup_panics, 0);
}

#[test]
fn abandoned_result_destructor_panic_does_not_skip_other_cleanup() {
    struct Panics;
    impl Drop for Panics {
        fn drop(&mut self) {
            panic!("result destructor");
        }
    }
    let drops = Arc::new(AtomicUsize::new(0));
    let ready = Barrier::new(3);
    let report = scope(n(2), |tasks| {
        drop(admitted(tasks.spawn((), |_, _| {
            ready.wait();
            Panics
        })));
        drop(admitted(tasks.spawn(owner(&drops, 1), |input, _| {
            ready.wait();
            input
        })));
        ready.wait();
    });
    assert_eq!(report.cleanup_panics, 1);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn fifo_send_failures_preserve_identity_and_close_retires_once() {
    let cancellation = Cancellation::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let (sender, mut receiver) = bounded_channel(n(2), &cancellation);
    assert!(matches!(receiver.try_receive(), Err(ReceiveError::Empty)));
    sent(sender.send(owner(&drops, 1)));
    sent(sender.send(owner(&drops, 2)));
    let input = owner(&drops, 3);
    let identity = input.identity.as_ref() as *const usize;
    let error = sender.try_send(input).err().unwrap();
    assert_eq!(error.reason, SendFailure::Full);
    assert_eq!(error.input.identity.as_ref() as *const usize, identity);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    drop(error);
    let first = receiver.try_receive().unwrap();
    assert_eq!(*first.identity, 1);
    drop(first);
    sender.close();
    let error = sender.send(owner(&drops, 4)).err().unwrap();
    assert_eq!(error.reason, SendFailure::Closed);
    drop(error);
    let second = receiver.receive().unwrap();
    assert_eq!(*second.identity, 2);
    drop(second);
    assert!(matches!(receiver.try_receive(), Err(ReceiveError::Closed)));
    receiver.close();
    receiver.close();
    assert_eq!(drops.load(Ordering::SeqCst), 4);
}

#[test]
fn blocked_send_wakes_for_capacity_disconnect_close_and_cancellation() {
    for action in 0..4 {
        let cancellation = Cancellation::new();
        let drops = Arc::new(AtomicUsize::new(0));
        let (sender, mut receiver) = bounded_channel(n(1), &cancellation);
        sent(sender.send(owner(&drops, 1)));
        let input = owner(&drops, 2);
        let identity = input.identity.as_ref() as *const usize;
        let channel = sender.channel.clone();
        thread::scope(|threads| {
            let sending = threads.spawn(|| sender.send(input));
            wait_blocked(&channel, 1, 0);
            match action {
                0 => drop(receiver.receive().unwrap()),
                1 => receiver.close(),
                2 => sender.close(),
                _ => cancellation.cancel(),
            }
            let result = sending.join().unwrap();
            if action == 0 {
                sent(result);
                assert_eq!(*receiver.receive().unwrap().identity, 2);
            } else {
                let error = result.err().unwrap();
                let expected = [
                    SendFailure::Full,
                    SendFailure::Disconnected,
                    SendFailure::Closed,
                    SendFailure::Cancelled,
                ]
                .into_iter()
                .nth(action)
                .unwrap();
                assert_eq!(error.reason, expected);
                assert_eq!(error.input.identity.as_ref() as *const usize, identity);
                drop(error);
            }
        });
        drop(receiver);
        assert_eq!(drops.load(Ordering::SeqCst), 2);
    }
}

#[test]
fn blocked_receive_wakes_for_send_last_sender_close_and_cancellation() {
    for action in 0..4 {
        let cancellation = Cancellation::new();
        let (sender, mut receiver) = bounded_channel(n(1), &cancellation);
        let channel = sender.channel.clone();
        thread::scope(|threads| {
            let receiving = threads.spawn(|| receiver.receive());
            wait_blocked(&channel, 0, 1);
            match action {
                0 => sent(sender.send(53)),
                1 => drop(sender),
                2 => sender.close(),
                _ => cancellation.cancel(),
            }
            let result = receiving.join().unwrap();
            match action {
                0 => assert_eq!(result, Ok(53)),
                1 => assert_eq!(result, Err(ReceiveError::Disconnected)),
                2 => assert_eq!(result, Err(ReceiveError::Closed)),
                _ => assert_eq!(result, Err(ReceiveError::Cancelled)),
            }
        });
    }
}

#[test]
fn receiver_drop_discards_queue_and_cancelled_send_returns_input() {
    let drops = Arc::new(AtomicUsize::new(0));
    let cancellation = Cancellation::new();
    let (sender, receiver) = bounded_channel(n(3), &cancellation);
    let retained_sender = sender.fork();
    sent(sender.send(owner(&drops, 1)));
    sent(retained_sender.send(owner(&drops, 2)));
    drop(receiver);
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    let error = sender.send(owner(&drops, 3)).err().unwrap();
    assert_eq!(error.reason, SendFailure::Disconnected);
    drop(error);
    let (sender, mut receiver) = bounded_channel(n(1), &cancellation);
    sent(sender.send(owner(&drops, 4)));
    cancellation.cancel();
    let input = owner(&drops, 5);
    let identity = input.identity.as_ref() as *const usize;
    let error = sender.send(input).err().unwrap();
    assert_eq!(error.reason, SendFailure::Cancelled);
    assert_eq!(error.input.identity.as_ref() as *const usize, identity);
    drop(error);
    assert!(matches!(receiver.receive(), Err(ReceiveError::Cancelled)));
    receiver.close();
    assert_eq!(drops.load(Ordering::SeqCst), 5);
}

#[test]
fn scope_teardown_wakes_channel_waiters_and_retires_borrowed_messages() {
    let mut borrowed = 61;
    let report = scope(n(1), |tasks| {
        let (sender, mut receiver) = bounded_channel(n(1), &tasks.cancellation());
        sent(sender.send(&mut borrowed));
        let input = Box::new(67);
        let (other_sender, other_receiver) = bounded_channel(n(1), &tasks.cancellation());
        sent(other_sender.send(input));
        let channel = other_sender.channel.clone();
        drop(admitted(tasks.spawn(other_sender, |sender, _| {
            let _keep_receiver = other_receiver;
            let error = sender.send(Box::new(71)).err().unwrap();
            assert_eq!(error.reason, SendFailure::Cancelled);
            assert_eq!(*error.input, 71);
        })));
        wait_blocked(&channel, 1, 0);
        *receiver.receive().unwrap() += 1;
    });
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(borrowed, 62);
}

#[test]
fn cancelled_task_entry_destroys_input_and_closure_without_running_user_code() {
    let drops = Arc::new(AtomicUsize::new(0));
    let cancellation = Cancellation::new();
    cancellation.cancel();
    let captured = owner(&drops, 2);
    let result = run_task(
        owner(&drops, 1),
        move |input, _| {
            drop(captured);
            drop(input);
            panic!("cancelled task must not run");
        },
        &cancellation,
    );
    assert!(matches!(result, TaskOutcome::Cancelled));
    assert_eq!(drops.load(Ordering::SeqCst), 2);
}

#[test]
fn channel_close_runs_reentrant_destructors_after_disconnect_and_without_locks() {
    struct Callback(Box<dyn FnOnce() + Send>);
    impl Drop for Callback {
        fn drop(&mut self) {
            let callback = std::mem::replace(&mut self.0, Box::new(|| {}));
            callback();
        }
    }
    let cancellation = Cancellation::new();
    let (sender, mut receiver) = bounded_channel::<Callback>(n(1), &cancellation);
    let reentrant = sender.fork();
    let drops = Arc::new(AtomicUsize::new(0));
    let seen = drops.clone();
    sent(sender.send(Callback(Box::new(move || {
        let error = reentrant.try_send(Callback(Box::new(|| {}))).err().unwrap();
        assert_eq!(error.reason, SendFailure::Disconnected);
        seen.fetch_add(1, Ordering::SeqCst);
        drop(error);
    }))));
    receiver.close();
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[test]
fn channel_destructor_panic_detaches_queue_and_drops_remaining_owners_once() {
    struct Panics {
        panic: bool,
        drops: Arc<AtomicUsize>,
    }
    impl Drop for Panics {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
            assert!(!self.panic, "queued destructor");
        }
    }
    let cancellation = Cancellation::new();
    let drops = Arc::new(AtomicUsize::new(0));
    let (sender, mut receiver) = bounded_channel(n(2), &cancellation);
    sent(sender.send(Panics {
        panic: true,
        drops: drops.clone(),
    }));
    sent(sender.send(Panics {
        panic: false,
        drops: drops.clone(),
    }));
    assert!(catch_unwind(AssertUnwindSafe(|| receiver.close())).is_err());
    assert_eq!(drops.load(Ordering::SeqCst), 2);
    let error = sender
        .send(Panics {
            panic: false,
            drops: drops.clone(),
        })
        .err()
        .unwrap();
    assert_eq!(error.reason, SendFailure::Disconnected);
    drop(error);
    receiver.close();
    assert_eq!(drops.load(Ordering::SeqCst), 3);
}

#[test]
fn task_results_may_borrow_the_enclosing_environment() {
    let values = [3, 5, 8];
    let report = scope(n(1), |tasks| {
        let task = admitted(tasks.spawn(&values, |input, _| &input[1..]));
        completed(task)
    });
    assert_eq!(report.body.ok(), Some(&[5, 8][..]));
    assert_eq!(report.unjoined_panics, 0);
    assert_eq!(report.cleanup_panics, 0);
}

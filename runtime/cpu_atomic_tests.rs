use super::*;

struct ReleaseStart(crate::task_runtime::Cancellation);
impl Drop for ReleaseStart {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

const ORDERS: [Order; 5] = [
    Order::Relaxed,
    Order::Acquire,
    Order::Release,
    Order::AcqRel,
    Order::SeqCst,
];
const LOADS: [bool; 5] = [true, true, false, false, true];
const STORES: [bool; 5] = [true, false, true, false, true];
const FAILURES: [[bool; 5]; 5] = [
    [true, false, false, false, false],
    [true, true, false, false, false],
    [true, false, false, false, false],
    [true, true, false, false, false],
    [true, true, false, false, true],
];

#[test]
fn explicit_order_tables_and_process_atomic_thread_capabilities() {
    for (i, order) in ORDERS.into_iter().enumerate() {
        assert_eq!(order.permits_load(), LOADS[i]);
        assert_eq!(order.permits_store(), STORES[i]);
        for (j, failure) in ORDERS.into_iter().enumerate() {
            assert_eq!(order.permits_failure(failure), FAILURES[i][j]);
        }
    }
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Atomic<i32>>();
    send_sync::<Atomic<i64>>();
    send_sync::<Atomic<bool>>();
}

macro_rules! common_cases {
    ($family:ident, $old:expr, $new:expr) => {{
        let old = $old;
        let new = $new;
        for (i, order) in ORDERS.into_iter().enumerate() {
            let cell = $family::new(old);
            assert_eq!(
                cell.load(order),
                if LOADS[i] {
                    Ok(old)
                } else {
                    Err(AtomicError::InvalidLoadOrder)
                }
            );
            assert_eq!(cell.load(Order::Relaxed), Ok(old));
            assert_eq!(
                cell.store(new, order),
                if STORES[i] {
                    Ok(())
                } else {
                    Err(AtomicError::InvalidStoreOrder)
                }
            );
            assert_eq!(
                cell.load(Order::Relaxed),
                Ok(if STORES[i] { new } else { old })
            );
            assert_eq!(
                cell.exchange(old, order),
                Ok(if STORES[i] { new } else { old })
            );
            assert_eq!(cell.load(Order::Relaxed), Ok(old));
            for (j, failure) in ORDERS.into_iter().enumerate() {
                let cell = $family::new(old);
                if FAILURES[i][j] {
                    assert_eq!(
                        cell.compare_exchange(new, old, order, failure),
                        Ok((old, false))
                    );
                    assert_eq!(cell.load(Order::Relaxed), Ok(old));
                    assert_eq!(
                        cell.compare_exchange(old, new, order, failure),
                        Ok((old, true))
                    );
                    assert_eq!(
                        cell.compare_exchange_weak(old, old, order, failure),
                        Ok((new, false))
                    );
                    loop {
                        match cell
                            .compare_exchange_weak(new, old, order, failure)
                            .unwrap()
                        {
                            (observed, true) => {
                                assert_eq!(observed, new);
                                break;
                            }
                            (observed, false) => assert_eq!(observed, new),
                        }
                    }
                    assert_eq!(cell.load(Order::Relaxed), Ok(old));
                } else {
                    // Test both matching and mismatching expected values: an
                    // illegal order must not be laundered through CAS failure.
                    for expected in [old, new] {
                        assert_eq!(
                            cell.compare_exchange(expected, new, order, failure),
                            Err(AtomicError::InvalidCompareExchangeOrder)
                        );
                        assert_eq!(cell.load(Order::Relaxed), Ok(old));
                        assert_eq!(
                            cell.compare_exchange_weak(expected, new, order, failure),
                            Err(AtomicError::InvalidCompareExchangeOrder)
                        );
                        assert_eq!(cell.load(Order::Relaxed), Ok(old));
                    }
                }
            }
        }
    }};
}

#[test]
fn every_load_store_and_both_cas_order_edge_for_every_nominal_scalar() {
    common_cases!(Atomic, 7i32, 9i32);
    common_cases!(Atomic, 7i64, 9i64);
    common_cases!(Atomic, false, true);
    common_cases!(ThreadAtomic, 7i32, 9i32);
    common_cases!(ThreadAtomic, 7i64, 9i64);
    common_cases!(ThreadAtomic, false, true);
}

macro_rules! integer_cases {
    ($family:ident, $scalar:ty) => {{
        for order in ORDERS {
            for old in [<$scalar>::MIN, <$scalar>::MAX, -1, 0, 1] {
                for rhs in [<$scalar>::MIN, <$scalar>::MAX, -1, 0, 1] {
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_add(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old.wrapping_add(rhs)));
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_sub(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old.wrapping_sub(rhs)));
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_mul(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old.wrapping_mul(rhs)));
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_and(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old & rhs));
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_or(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old | rhs));
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_xor(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old ^ rhs));
                    let cell = $family::new(old);
                    let division = if rhs == 0 {
                        Err(AtomicError::DivisionByZero)
                    } else if old == <$scalar>::MIN && rhs == -1 {
                        Err(AtomicError::DivisionOverflow)
                    } else {
                        Ok(old)
                    };
                    assert_eq!(cell.fetch_div(rhs, order), division);
                    assert_eq!(
                        cell.load(Order::Relaxed),
                        Ok(if division.is_ok() { old / rhs } else { old })
                    );
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_rem(rhs, order), division);
                    assert_eq!(
                        cell.load(Order::Relaxed),
                        Ok(if division.is_ok() { old % rhs } else { old })
                    );
                }
                let cell = $family::new(old);
                assert_eq!(cell.fetch_neg(order), Ok(old));
                assert_eq!(cell.load(Order::Relaxed), Ok(old.wrapping_neg()));
                for count in [
                    -1,
                    0,
                    1,
                    <$scalar>::BITS as $scalar - 1,
                    <$scalar>::BITS as $scalar,
                    <$scalar>::BITS as $scalar + 1,
                ] {
                    let valid = count >= 0 && count < <$scalar>::BITS as $scalar;
                    let cell = $family::new(old);
                    assert_eq!(
                        cell.fetch_shl(count, order),
                        if valid {
                            Ok(old)
                        } else {
                            Err(AtomicError::ShiftOutOfRange)
                        }
                    );
                    assert_eq!(
                        cell.load(Order::Relaxed),
                        Ok(if valid {
                            old.wrapping_shl(count as u32)
                        } else {
                            old
                        })
                    );
                    let cell = $family::new(old);
                    assert_eq!(
                        cell.fetch_shr(count, order),
                        if valid {
                            Ok(old)
                        } else {
                            Err(AtomicError::ShiftOutOfRange)
                        }
                    );
                    assert_eq!(
                        cell.load(Order::Relaxed),
                        Ok(if valid {
                            old.wrapping_shr(count as u32)
                        } else {
                            old
                        })
                    );
                }
            }
            // Distinguish truncated division and the dividend's remainder sign.
            let cell = $family::new(-7 as $scalar);
            assert_eq!(cell.fetch_div(3, order), Ok(-7));
            assert_eq!(cell.load(Order::Relaxed), Ok(-2));
            let cell = $family::new(-7 as $scalar);
            assert_eq!(cell.fetch_rem(3, order), Ok(-7));
            assert_eq!(cell.load(Order::Relaxed), Ok(-1));
        }
    }};
}

#[test]
fn frozen_integer_edges_all_operations_orders_widths_and_families() {
    integer_cases!(Atomic, i32);
    integer_cases!(Atomic, i64);
    integer_cases!(ThreadAtomic, i32);
    integer_cases!(ThreadAtomic, i64);
}

macro_rules! boolean_cases {
    ($family:ident) => {
        for order in ORDERS {
            for old in [false, true] {
                for rhs in [false, true] {
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_and(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old & rhs));
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_or(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old | rhs));
                    let cell = $family::new(old);
                    assert_eq!(cell.fetch_xor(rhs, order), Ok(old));
                    assert_eq!(cell.load(Order::Relaxed), Ok(old ^ rhs));
                }
                let cell = $family::new(old);
                assert_eq!(cell.fetch_not(order), Ok(old));
                assert_eq!(cell.load(Order::Relaxed), Ok(!old));
            }
        }
    };
}

#[test]
fn complete_boolean_truth_tables_for_every_order_and_family() {
    boolean_cases!(Atomic);
    boolean_cases!(ThreadAtomic);
}

#[test]
fn contended_synthesized_multiply_preserves_every_old_value() {
    let cell = Atomic::new(1i64);
    let start = crate::task_runtime::Cancellation::new();
    let mut observed = std::thread::scope(|threads| {
        let release = ReleaseStart(start.clone());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let cell = &cell;
            let start = &start;
            handles.push(threads.spawn(move || {
                start.wait_cancelled();
                (0..128)
                    .map(|_| cell.fetch_mul(3, Order::AcqRel).unwrap())
                    .collect::<Vec<_>>()
            }));
        }
        release.0.cancel();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    let mut expected = Vec::new();
    let mut value = 1i64;
    for _ in 0..512 {
        expected.push(value);
        value = value.wrapping_mul(3);
    }
    assert_eq!(cell.load(Order::Acquire), Ok(value));
    expected.sort_unstable();
    observed.sort_unstable();
    assert_eq!(observed, expected);
}

#[test]
fn contended_division_recomputes_from_actual_cas_observations() {
    let cell = Atomic::new(1i64 << 60);
    let start = crate::task_runtime::Cancellation::new();
    let mut observed = std::thread::scope(|threads| {
        let release = ReleaseStart(start.clone());
        let mut handles = Vec::new();
        for _ in 0..4 {
            let cell = &cell;
            let start = &start;
            handles.push(threads.spawn(move || {
                start.wait_cancelled();
                (0..12)
                    .map(|_| cell.fetch_div(2, Order::SeqCst).unwrap())
                    .collect::<Vec<_>>()
            }));
        }
        release.0.cancel();
        handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    observed.sort_unstable();
    assert_eq!(
        observed,
        (13..=60).map(|shift| 1i64 << shift).collect::<Vec<_>>()
    );
    assert_eq!(cell.load(Order::SeqCst), Ok(1i64 << 12));
}

#[test]
fn division_and_remainder_correction_races_have_only_actual_observation_outcomes() {
    for order in ORDERS {
        for remainder in [false, true] {
            for _ in 0..64 {
                let cell = Atomic::new(i64::MIN);
                let start = crate::task_runtime::Cancellation::new();
                let (result, correction) = std::thread::scope(|threads| {
                    let release = ReleaseStart(start.clone());
                    let operation = threads.spawn(|| {
                        start.wait_cancelled();
                        if remainder {
                            cell.fetch_rem(-1, order)
                        } else {
                            cell.fetch_div(-1, order)
                        }
                    });
                    let correction = threads.spawn(|| {
                        start.wait_cancelled();
                        cell.compare_exchange(i64::MIN, 7, Order::SeqCst, Order::SeqCst)
                    });
                    release.0.cancel();
                    (operation.join().unwrap(), correction.join().unwrap())
                });
                assert_eq!(correction, Ok((i64::MIN, true)));
                match result {
                    Err(AtomicError::DivisionOverflow) => {
                        assert_eq!(cell.load(Order::SeqCst), Ok(7));
                    }
                    Ok(7) => {
                        assert_eq!(cell.load(Order::SeqCst), Ok(if remainder { 0 } else { -7 }));
                    }
                    unexpected => panic!("impossible correction-race result: {unexpected:?}"),
                }
            }
        }
    }
}

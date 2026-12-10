use khan::ownership::*;

fn allocation(place: u32) -> Op {
    Op::Allocate {
        place: Place(place),
        region: Region(0),
        capabilities: Capabilities {
            transfer: true,
            share: true,
        },
    }
}
fn single(operations: Vec<Op>) -> OwnershipProgram {
    OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![BasicBlock {
            id: BlockId(0),
            operations,
            terminator: Terminator::Return,
        }],
    }
}
fn valid(program: OwnershipProgram) {
    verify(&program, &VerificationLimits::default()).unwrap();
}
fn rejects(operations: Vec<Op>, code: &str) {
    assert_eq!(
        verify(&single(operations), &VerificationLimits::default())
            .unwrap_err()
            .code,
        code
    );
}

#[test]
fn moves_transfer_unique_ownership_and_reject_old_owner() {
    valid(single(vec![
        allocation(1),
        Op::Move {
            from: Place(1),
            to: Place(2),
        },
        Op::Drop { place: Place(2) },
    ]));
    rejects(
        vec![
            allocation(1),
            Op::Move {
                from: Place(1),
                to: Place(2),
            },
            Op::Access {
                place: Place(1),
                kind: AccessKind::Read,
            },
        ],
        "O100",
    );
    rejects(
        vec![
            allocation(1),
            allocation(2),
            Op::Move {
                from: Place(1),
                to: Place(2),
            },
        ],
        "O103",
    );
    rejects(
        vec![
            allocation(1),
            Op::Drop { place: Place(1) },
            Op::Drop { place: Place(1) },
        ],
        "O100",
    );
}

#[test]
fn loans_enforce_aliasing_and_end_explicitly() {
    valid(single(vec![
        allocation(1),
        Op::Borrow {
            loan: LoanId(1),
            place: Place(1),
            kind: LoanKind::Shared,
            region: Region(0),
        },
        Op::Access {
            place: Place(1),
            kind: AccessKind::Read,
        },
        Op::AccessLoan {
            loan: LoanId(1),
            kind: AccessKind::Read,
        },
        Op::EndLoan { loan: LoanId(1) },
        Op::Drop { place: Place(1) },
    ]));
    rejects(
        vec![
            allocation(1),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Shared,
                region: Region(0),
            },
            Op::Access {
                place: Place(1),
                kind: AccessKind::Write,
            },
        ],
        "O101",
    );
    rejects(
        vec![
            allocation(1),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Exclusive,
                region: Region(0),
            },
            Op::Access {
                place: Place(1),
                kind: AccessKind::Read,
            },
        ],
        "O101",
    );
    rejects(
        vec![
            allocation(1),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Shared,
                region: Region(0),
            },
            Op::Move {
                from: Place(1),
                to: Place(2),
            },
        ],
        "O101",
    );
}

#[test]
fn forgotten_jobs_retain_memory_and_access_rights() {
    let submit = Op::Submit {
        job: JobId(1),
        reads: vec![],
        writes: vec![Place(1)],
    };
    rejects(
        vec![
            allocation(1),
            submit.clone(),
            Op::Abandon { job: JobId(1) },
            Op::Access {
                place: Place(1),
                kind: AccessKind::Write,
            },
        ],
        "O101",
    );
    valid(single(vec![
        allocation(1),
        submit,
        Op::Abandon { job: JobId(1) },
        Op::Drop { place: Place(1) },
    ]));
}

#[test]
fn exclusive_loan_is_usable_only_through_its_own_handle() {
    valid(single(vec![
        allocation(1),
        Op::Borrow {
            loan: LoanId(1),
            place: Place(1),
            kind: LoanKind::Exclusive,
            region: Region(0),
        },
        Op::AccessLoan {
            loan: LoanId(1),
            kind: AccessKind::Write,
        },
        Op::EndLoan { loan: LoanId(1) },
        Op::Access {
            place: Place(1),
            kind: AccessKind::Write,
        },
        Op::Drop { place: Place(1) },
    ]));
    rejects(
        vec![
            allocation(1),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Shared,
                region: Region(0),
            },
            Op::AccessLoan {
                loan: LoanId(1),
                kind: AccessKind::Write,
            },
        ],
        "O101",
    );
    rejects(
        vec![
            allocation(1),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Exclusive,
                region: Region(0),
            },
            Op::Submit {
                job: JobId(1),
                reads: vec![Place(1)],
                writes: vec![],
            },
        ],
        "O101",
    );
}

#[test]
fn nested_regions_forbid_escaping_loans_and_pending_scoped_storage() {
    let alloc = Op::Allocate {
        place: Place(1),
        region: Region(1),
        capabilities: Capabilities {
            transfer: true,
            share: true,
        },
    };
    valid(single(vec![
        Op::BeginRegion { region: Region(1) },
        alloc.clone(),
        Op::Borrow {
            loan: LoanId(1),
            place: Place(1),
            kind: LoanKind::Shared,
            region: Region(1),
        },
        Op::EndLoan { loan: LoanId(1) },
        Op::Drop { place: Place(1) },
        Op::EndRegion { region: Region(1) },
    ]));
    rejects(
        vec![
            Op::BeginRegion { region: Region(1) },
            alloc.clone(),
            Op::Borrow {
                loan: LoanId(1),
                place: Place(1),
                kind: LoanKind::Shared,
                region: Region(0),
            },
        ],
        "O102",
    );
    rejects(
        vec![
            Op::BeginRegion { region: Region(1) },
            alloc,
            Op::Submit {
                job: JobId(1),
                reads: vec![Place(1)],
                writes: vec![],
            },
            Op::Abandon { job: JobId(1) },
            Op::Drop { place: Place(1) },
            Op::EndRegion { region: Region(1) },
        ],
        "O102",
    );
}

#[test]
fn shared_jobs_allow_reads_but_block_mutation_and_overlapping_writes() {
    valid(single(vec![
        allocation(1),
        Op::Submit {
            job: JobId(1),
            reads: vec![Place(1)],
            writes: vec![],
        },
        Op::Submit {
            job: JobId(2),
            reads: vec![Place(1)],
            writes: vec![],
        },
        Op::Access {
            place: Place(1),
            kind: AccessKind::Read,
        },
        Op::Complete { job: JobId(1) },
        Op::Complete { job: JobId(2) },
        Op::Drop { place: Place(1) },
    ]));
    rejects(
        vec![
            allocation(1),
            Op::Submit {
                job: JobId(1),
                reads: vec![Place(1)],
                writes: vec![],
            },
            Op::Access {
                place: Place(1),
                kind: AccessKind::Write,
            },
        ],
        "O101",
    );
    rejects(
        vec![
            allocation(1),
            Op::Submit {
                job: JobId(1),
                reads: vec![],
                writes: vec![Place(1), Place(1)],
            },
        ],
        "O101",
    );
    rejects(
        vec![
            allocation(1),
            Op::Submit {
                job: JobId(1),
                reads: vec![Place(1)],
                writes: vec![Place(1)],
            },
        ],
        "O101",
    );
    rejects(
        vec![
            allocation(1),
            Op::Submit {
                job: JobId(1),
                reads: vec![],
                writes: vec![Place(1)],
            },
            Op::Submit {
                job: JobId(2),
                reads: vec![],
                writes: vec![Place(1)],
            },
        ],
        "O101",
    );
}

#[test]
fn completion_releases_allocation_after_owner_and_handle_are_gone() {
    let program = single(vec![
        allocation(1),
        Op::Submit {
            job: JobId(1),
            reads: vec![],
            writes: vec![Place(1)],
        },
        Op::Abandon { job: JobId(1) },
        Op::Drop { place: Place(1) },
        Op::Complete { job: JobId(1) },
    ]);
    let checked = verify(&program, &VerificationLimits::default()).unwrap();
    assert_eq!(checked.exit_summaries()[0].retained_allocations, 0);
    assert_eq!(checked.exit_summaries()[0].pending_jobs, 0);
}

#[test]
fn failed_outputs_need_explicit_reinitialization() {
    let prefix = vec![
        allocation(1),
        Op::Submit {
            job: JobId(1),
            reads: vec![],
            writes: vec![Place(1)],
        },
        Op::Fail {
            job: JobId(1),
            completion_known: true,
        },
    ];
    let mut bad = prefix.clone();
    bad.push(Op::Access {
        place: Place(1),
        kind: AccessKind::Read,
    });
    rejects(bad, "O104");
    let mut good = prefix;
    good.extend([
        Op::Reinitialize { place: Place(1) },
        Op::Access {
            place: Place(1),
            kind: AccessKind::Read,
        },
        Op::Drop { place: Place(1) },
    ]);
    valid(single(good));
}

#[test]
fn unknown_completion_remains_quarantined_even_after_abandonment() {
    let prefix = vec![
        allocation(1),
        Op::Submit {
            job: JobId(1),
            reads: vec![],
            writes: vec![Place(1)],
        },
        Op::Fail {
            job: JobId(1),
            completion_known: false,
        },
    ];
    let mut bad = prefix.clone();
    bad.push(Op::Complete { job: JobId(1) });
    rejects(bad, "O105");
    let mut bad = prefix.clone();
    bad.push(Op::Reinitialize { place: Place(1) });
    rejects(bad, "O101");
    let mut leaked = prefix.clone();
    leaked.extend([Op::Abandon { job: JobId(1) }, Op::Drop { place: Place(1) }]);
    let checked = verify(&single(leaked), &VerificationLimits::default()).unwrap();
    assert_eq!(checked.exit_summaries()[0].retained_allocations, 1);
    assert_eq!(checked.exit_summaries()[0].quarantined_jobs, 1);
    let mut resolved = prefix;
    resolved.extend([
        Op::Fail {
            job: JobId(1),
            completion_known: true,
        },
        Op::Reinitialize { place: Place(1) },
        Op::Drop { place: Place(1) },
    ]);
    valid(single(resolved));
}

#[test]
fn cross_thread_rights_require_payload_capabilities() {
    let no_caps = Op::Allocate {
        place: Place(1),
        region: Region(0),
        capabilities: Capabilities {
            transfer: false,
            share: false,
        },
    };
    rejects(
        vec![
            no_caps.clone(),
            Op::Spawn {
                job: JobId(1),
                reads: vec![Place(1)],
                writes: vec![],
            },
        ],
        "O106",
    );
    rejects(
        vec![
            no_caps,
            Op::Spawn {
                job: JobId(1),
                reads: vec![],
                writes: vec![Place(1)],
            },
        ],
        "O106",
    );
    valid(single(vec![
        allocation(1),
        Op::Spawn {
            job: JobId(1),
            reads: vec![],
            writes: vec![Place(1)],
        },
        Op::Complete { job: JobId(1) },
        Op::Drop { place: Place(1) },
    ]));
}

fn block(id: u32, operations: Vec<Op>, terminator: Terminator) -> BasicBlock {
    BasicBlock {
        id: BlockId(id),
        operations,
        terminator,
    }
}

#[test]
fn joins_require_the_same_live_owner_and_loan_state() {
    let base = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(
                0,
                vec![allocation(1)],
                Terminator::Branch {
                    then_block: BlockId(1),
                    else_block: BlockId(2),
                },
            ),
            block(1, vec![], Terminator::Goto(BlockId(3))),
            block(2, vec![], Terminator::Goto(BlockId(3))),
            block(3, vec![Op::Drop { place: Place(1) }], Terminator::Return),
        ],
    };
    valid(base.clone());
    let mut moved = base.clone();
    moved.blocks[1].operations.push(Op::Move {
        from: Place(1),
        to: Place(2),
    });
    assert_eq!(
        verify(&moved, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "O200"
    );
    let mut borrowed = base;
    borrowed.blocks[1].operations.push(Op::Borrow {
        loan: LoanId(1),
        place: Place(1),
        kind: LoanKind::Shared,
        region: Region(0),
    });
    assert_eq!(
        verify(&borrowed, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "O200"
    );
}

#[test]
fn loop_backedges_preserve_affine_state_but_allow_local_allocate_drop() {
    let mut program = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(0, vec![allocation(1)], Terminator::Goto(BlockId(1))),
            block(
                1,
                vec![],
                Terminator::Branch {
                    then_block: BlockId(2),
                    else_block: BlockId(3),
                },
            ),
            block(
                2,
                vec![allocation(2), Op::Drop { place: Place(2) }],
                Terminator::Goto(BlockId(1)),
            ),
            block(3, vec![Op::Drop { place: Place(1) }], Terminator::Return),
        ],
    };
    valid(program.clone());
    program.blocks[2].operations = vec![Op::Move {
        from: Place(1),
        to: Place(2),
    }];
    assert_eq!(
        verify(&program, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "O200"
    );
}

#[test]
fn invalid_cfg_and_unclosed_resources_are_rejected() {
    rejects(vec![allocation(1)], "O201");
    let missing = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![block(0, vec![], Terminator::Goto(BlockId(9)))],
    };
    assert_eq!(
        verify(&missing, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "O001"
    );
    let unreachable = OwnershipProgram {
        entry: BlockId(0),
        blocks: vec![
            block(0, vec![], Terminator::Return),
            block(1, vec![], Terminator::Return),
        ],
    };
    assert_eq!(
        verify(&unreachable, &VerificationLimits::default())
            .unwrap_err()
            .code,
        "O002"
    );
    rejects(vec![Op::Complete { job: JobId(99) }], "O105");
}

#[test]
fn resource_limits_cover_submission_operands_not_only_opcode_count() {
    let program = single(vec![
        allocation(1),
        Op::Submit {
            job: JobId(1),
            reads: vec![Place(1); 100],
            writes: vec![],
        },
        Op::Complete { job: JobId(1) },
        Op::Drop { place: Place(1) },
    ]);
    let limits = VerificationLimits {
        max_operations: 10,
        ..VerificationLimits::default()
    };
    assert_eq!(verify(&program, &limits).unwrap_err().code, "O300");
}

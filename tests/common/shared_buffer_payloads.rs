pub fn direct(family: &str, strong: &str) -> String {
    format!(
        r#"
        fn view(in owner {strong}[Buffer<i64>])->in owner.payload Buffer<i64> effects [] {{
            owner {family}.shared.payload[Buffer<i64>]
        }}
        fn answer()->i64 effects [allocation trap nontermination-possible] {{
            3 buffer.new let data
            data 0 -7 buffer.set data 2 37 buffer.set
            data {family}.shared.new[Buffer<i64>] let owner
            owner {family}.shared.downgrade[Buffer<i64>] let weak
            owner {family}.shared.retain[Buffer<i64>] let twin
            owner view let borrowed
            borrowed buffer.len borrowed 0 buffer.get + borrowed 2 buffer.get + borrowed drop
            weak {family}.weak.upgrade.match[Buffer<i64>]
                {{let hit hit view 2 buffer.get hit {family}.shared.drop[Buffer<i64>]}}
                {{-1000}} +
            owner {family}.shared.try_unwrap.match[Buffer<i64>]
                {{buffer.drop -2000}}
                {{let same same view 2 buffer.get same {family}.shared.drop[Buffer<i64>]}} +
            twin {family}.shared.try_unwrap.match[Buffer<i64>]
                {{let extracted extracted 1 43 buffer.set
                  extracted buffer.len extracted 1 buffer.get + extracted buffer.drop}}
                {{{family}.shared.drop[Buffer<i64>] -3000}} +
            weak {family}.weak.upgrade.match[Buffer<i64>]
                {{{family}.shared.drop[Buffer<i64>] -4000}} {{5}} +
            weak {family}.weak.drop[Buffer<i64>]
        }}
        fn main() effects [allocation trap nontermination-possible host-io] {{answer println}}
        "#
    )
}

pub fn nested(family: &str, full: bool) -> String {
    let constructor = if full {
        "3 buffer.new let data data 0 11 buffer.set \
         2 buffer.new let tail tail 0 17 buffer.set \
         data 19 record.new Inner tail record.new Bundle enum.new Choice Full"
    } else {
        "73 enum.new Choice Number"
    };
    format!(
        r#"
        record Inner {{data Buffer<i64>, marker i64}}
        record Bundle {{inner Inner, tail Buffer<i64>}}
        enum Choice {{Full Bundle, Number i64}}
        fn answer()->i64 effects [allocation trap nontermination-possible] {{
            {constructor} {family}.shared.new[Choice] let owner
            owner {family}.shared.payload[Choice]
            enum.match Choice {{
                Full {{let view
                    view field.with Bundle inner in {{field.get Inner marker}}
                    view field.with Bundle inner in {{field.with Inner data in {{buffer.len}}}} +
                    view field.with Bundle inner in {{field.with Inner data in {{0 buffer.get}}}} +
                    view field.with Bundle tail in {{0 buffer.get}} + view drop
                }}
                Number {{}}
            }}
            owner {family}.shared.try_unwrap.match[Choice] {{
                enum.match Choice {{
                    Full {{let bundle
                        bundle field.take Bundle inner let inner
                        inner field.take Inner data let extracted
                        extracted 0 43 buffer.set extracted 0 buffer.get
                        extracted buffer.drop
                        2 buffer.new inner field.init Inner data
                        inner bundle field.init Bundle inner
                        bundle field.with Bundle inner in {{field.with Inner data in {{buffer.len}}}} +
                        bundle field.with Bundle tail in {{0 buffer.get}} + bundle drop
                    }}
                    Number {{}}
                }}
            }} {{{family}.shared.drop[Choice] -1000}} +
        }}
        fn main() effects [allocation trap nontermination-possible host-io] {{answer println}}
        "#
    )
}

pub fn edges(family: &str) -> String {
    format!(
        r#"
        enum Choice {{Owned Buffer<i64>, Number i64}}
        record Links {{local LocalShared[Choice], atomic AtomicShared[Choice],
                      local_weak LocalWeak[Choice], atomic_weak AtomicWeak[Choice]}}
        fn answer()->i64 effects [allocation trap nontermination-possible] {{
            2 buffer.new let left left 0 17 buffer.set
            left enum.new Choice Owned local.shared.new[Choice] let local_owner
            3 buffer.new let right right 0 23 buffer.set
            right enum.new Choice Owned atomic.shared.new[Choice] let atomic_owner
            local_owner local.shared.retain[Choice]
            atomic_owner atomic.shared.retain[Choice]
            local_owner local.shared.downgrade[Choice]
            atomic_owner atomic.shared.downgrade[Choice]
            record.new Links {family}.shared.new[Links] let parent
            local_owner local.shared.drop[Choice] atomic_owner atomic.shared.drop[Choice]
            parent {family}.shared.payload[Links] let view
            view field.with Links local in {{local.shared.payload[Choice]
                enum.match Choice {{Owned {{0 buffer.get}} Number {{}}}}}}
            view field.with Links atomic in {{atomic.shared.payload[Choice]
                enum.match Choice {{Owned {{0 buffer.get}} Number {{}}}}}} +
            view field.with Links local_weak in {{local.weak.upgrade.match[Choice]
                {{let hit hit local.shared.payload[Choice]
                  enum.match Choice {{Owned {{buffer.len}} Number {{}}}}
                  hit local.shared.drop[Choice]}} {{-1000}}}} +
            view field.with Links atomic_weak in {{atomic.weak.upgrade.match[Choice]
                {{let hit hit atomic.shared.payload[Choice]
                  enum.match Choice {{Owned {{buffer.len}} Number {{}}}}
                  hit atomic.shared.drop[Choice]}} {{-2000}}}} + view drop
            parent {family}.shared.drop[Links]
        }}
        fn main() effects [allocation trap nontermination-possible host-io] {{answer println}}
        "#
    )
}

pub fn recovery(family: &str, mode: i64) -> String {
    format!(
        r#"
        record Payload {{data Buffer<i64>}}
        enum Choice {{Owned Payload, Number i64}}
        fn answer(mode i64)->i64 effects [allocation trap nontermination-possible host-io] {{
            3 buffer.new let data data 0 37 buffer.set
            data record.new Payload enum.new Choice Owned
            {family}.shared.new[Choice] let owner
            owner {family}.shared.downgrade[Choice] let weak
            "before" text.print
            mode 1 == if {{trap}}
            mode 2 == if {{
                owner {family}.shared.payload[Choice]
                enum.match Choice {{Owned {{field.with Payload data in {{3 buffer.get}}}} Number {{}}}} drop
            }}
            mode 3 == if {{2097152 buffer.new buffer.drop}}
            "after" text.print
            weak {family}.weak.upgrade.match[Choice] {{let hit
                hit {family}.shared.payload[Choice]
                enum.match Choice {{Owned {{field.with Payload data in {{0 buffer.get}}}} Number {{}}}}
                hit {family}.shared.drop[Choice]
            }} {{-1000}} 5 +
            owner {family}.shared.drop[Choice] weak {family}.weak.drop[Choice]
        }}
        fn main() effects [allocation trap nontermination-possible host-io] {{{mode} answer println}}
        "#
    )
}

(async () => {
    const owned = khan.open("native Khan scalar map", [-9n, 0n, 7n]);
    try {
        const squares = await khan.mapAsync(owned, "api_square");
        const mixed = khan.functions.api_mix(-2147483648, 9223372036854775807n, 1.25, -2.5);
        return JSON.stringify({
            label: khan.label(owned),
            squares: squares.map(String),
            mixed: mixed.map(String),
            boolean: khan.functions.api_both(true, false),
        });
    } finally {
        khan.dispose(owned);
    }
})()

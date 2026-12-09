// Two runtimes, same rng_seed => identical unbiased select! branch choices.
#[cfg(tokio_unstable)]
fn run(seed: u64) -> Vec<u8> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .rng_seed(tokio::runtime::RngSeed::from_bytes(&seed.to_le_bytes()))
        .build()
        .unwrap();
    rt.block_on(async {
        let mut v = Vec::new();
        for _ in 0..64 {
            tokio::select! {
                _ = std::future::ready(()) => v.push(0),
                _ = std::future::ready(()) => v.push(1),
            }
        }
        v
    })
}
#[cfg(tokio_unstable)]
fn main() {
    let mut same = 0;
    let mut distinct_seeds = 0;
    for s in 0..100u64 {
        if run(s) == run(s) { same += 1; }
        if run(s) != run(s + 1000) { distinct_seeds += 1; }
    }
    println!("tokio_unstable=ON twin-equal {same}/100, differs-across-seeds {distinct_seeds}/100");
    assert_eq!(same, 100);
}
#[cfg(not(tokio_unstable))]
fn main() { eprintln!("tokio_unstable=OFF (cfg did not reach this build)"); std::process::exit(1); }

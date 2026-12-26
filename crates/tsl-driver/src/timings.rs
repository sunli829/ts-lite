//! `TSL_TIMINGS`: where the time of a compilation goes.

/// With `TSL_TIMINGS` set, how long each phase of a compilation took, on
/// stderr (`timing <phase>: <ms>`): for finding where a large program's
/// compilation spends its time.
pub(crate) struct Timings(Option<std::time::Instant>);

impl Timings {
    pub(crate) fn new() -> Self {
        Timings(std::env::var_os("TSL_TIMINGS").map(|_| std::time::Instant::now()))
    }

    /// Reports the phase `name` as ending now.
    pub(crate) fn lap(&mut self, name: &str) {
        if let Some(start) = &mut self.0 {
            let now = std::time::Instant::now();
            eprintln!(
                "timing {name}: {:.1} ms",
                (now - *start).as_secs_f64() * 1000.0
            );
            // (The parts of the phase, see `tsl_diagnostics::timing`.)
            tsl_diagnostics::timing::report("  ");
            *start = std::time::Instant::now();
        }
    }

    /// Names the files, for the places the timings give.
    pub(crate) fn files(&self, sources: &tsl_diagnostics::SourceMap) {
        if self.0.is_some() {
            for i in 0..sources.len() as u32 {
                let name = &sources.file(tsl_diagnostics::FileId(i)).name;
                eprintln!("timing file {i}: {name}");
            }
        }
    }

    /// Prints how many functions `mir` has, by the kind of their names.
    pub(crate) fn functions(&mut self, mir: &tsl_mir::Program, when: &str) {
        if self.0.is_none() {
            return;
        }
        let mut kinds: std::collections::HashMap<String, (usize, usize)> = Default::default();
        for f in &mir.funcs {
            let kind = f
                .name
                .split(['<', '#', '$', '@'])
                .skip(1)
                .last()
                .map_or("(plain)".to_string(), |k| k.chars().take(24).collect());
            let insts: usize = f.blocks.iter().map(|b| b.insts.len()).sum();
            let e = kinds.entry(kind).or_default();
            e.0 += 1;
            e.1 += insts;
        }
        let mut kinds: Vec<_> = kinds.into_iter().collect();
        kinds.sort_by_key(|k| std::cmp::Reverse(k.1 .1));
        eprintln!(
            "timing {} functions {when}, by the end of their names:",
            mir.funcs.len()
        );
        for (k, (n, insts)) in kinds.iter().take(12) {
            eprintln!("timing   {n} ({insts} instructions) {k}");
        }
        // By declaration place: the copies and their instructions.
        let mut places: std::collections::HashMap<(u32, u32), (usize, usize)> = Default::default();
        for f in &mir.funcs {
            let e = places.entry((f.source.file, f.source.line)).or_default();
            e.0 += 1;
            e.1 += f.blocks.iter().map(|b| b.insts.len()).sum::<usize>();
        }
        let mut places: Vec<_> = places.into_iter().collect();
        places.sort_by_key(|p| std::cmp::Reverse(p.1 .1));
        eprintln!("timing   by place (file:line copies instructions):");
        for ((file, line), (n, insts)) in places.iter().take(25) {
            let name = mir
                .source_files
                .get(*file as usize)
                .map_or("?", |s| s.as_str());
            let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
            eprintln!("timing     {name}:{line} {n} {insts}");
        }
        // (`TSL_WHO_REFS=<file name>:<line>`: what refers to the functions
        // declared there.)
        if let Some(want) = std::env::var("TSL_WHO_REFS")
            .ok()
            .filter(|_| when == "lowered")
        {
            let at = |f: &tsl_mir::Function| {
                let name = mir
                    .source_files
                    .get(f.source.file as usize)
                    .map_or("?", |s| s.as_str());
                let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
                format!("{name}:{}", f.source.line)
            };
            let targets: std::collections::HashSet<u32> = (0..mir.funcs.len() as u32)
                .filter(|&i| at(&mir.funcs[i as usize]) == want)
                .collect();
            let mut shown = 0;
            for (i, f) in mir.funcs.iter().enumerate() {
                for b in &f.blocks {
                    for inst in &b.insts {
                        let (tsl_mir::Inst::Call { func, .. }
                        | tsl_mir::Inst::NewClosure { func, .. }) = inst
                        else {
                            continue;
                        };
                        if targets.contains(&func.0) && shown < 80 {
                            shown += 1;
                            eprintln!(
                                "timing   ref {} <- {i} {} ({})",
                                func.0,
                                f.name.chars().take(50).collect::<String>(),
                                at(f)
                            );
                        }
                    }
                }
            }
        }
        *self.0.as_mut().expect("on") = std::time::Instant::now();
    }
}

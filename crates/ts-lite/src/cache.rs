//! Compiled modules kept on disk between runs ([`Vm::load_cached`]).

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use crate::{CompiledModule, Input, Inputs, LoadTimings, Result, Vm};

const MAGIC: &[u8; 8] = b"TSLCACH1";

/// A 128-bit hash of what a cached module depends on.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Hash(u128);

impl Hash {
    fn new() -> Self {
        Self(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d)
    }

    /// Adds `bytes`, their length first (so that parts do not run together).
    fn add(&mut self, bytes: &[u8]) {
        self.feed(&(bytes.len() as u64).to_le_bytes());
        self.feed(bytes);
    }

    fn feed(&mut self, bytes: &[u8]) {
        // (By words: sources are long.)
        let (words, rest) = bytes.as_chunks::<8>();
        for w in words {
            self.mix(u64::from_le_bytes(*w));
        }
        for &b in rest {
            self.mix(b.into());
        }
    }

    fn mix(&mut self, x: u64) {
        self.0 = (self.0 ^ u128::from(x)).wrapping_mul(0x0100_0000_0000_0000_0000_013b);
        self.0 ^= self.0 >> 64;
    }

    fn of(bytes: &[u8]) -> Self {
        let mut h = Self::new();
        h.add(bytes);
        h
    }
}

/// The running program, by its file: another build compiles differently.
fn program() -> Vec<u8> {
    let Ok(path) = std::env::current_exe() else {
        return Vec::new();
    };
    let mut out = path.to_string_lossy().into_owned().into_bytes();
    if let Ok(meta) = std::fs::metadata(&path) {
        out.extend(meta.len().to_le_bytes());
        if let Some(t) = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        {
            out.extend(t.as_nanos().to_le_bytes());
        }
    }
    out
}

/// The parts of a cache file, read from the front.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn number(&mut self) -> Option<usize> {
        let b = self.take(4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?) as usize)
    }
    fn text(&mut self) -> Option<&'a str> {
        let n = self.number()?;
        std::str::from_utf8(self.take(n)?).ok()
    }
    fn hash(&mut self) -> Option<Hash> {
        Some(Hash(u128::from_le_bytes(self.take(16)?.try_into().ok()?)))
    }
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    out.extend((text.len() as u32).to_le_bytes());
    out.extend(text.as_bytes());
}

impl Vm {
    /// Like [`Vm::load`], keeping the compiled module in directory `dir`:
    /// the next load of the same module takes it from there, as long as
    /// nothing it was compiled from changed (`source`, the files it
    /// imports, the modules and host functions registered, and the program
    /// itself, whose ts-lite may be another). Returns whether it did.
    ///
    /// `options` tells apart what ts-lite cannot see into: the settings of
    /// the project's transforms, for one. The files in `dir` are trusted as
    /// those given to [`Vm::load_bytes`] are. A cache that cannot be read
    /// or written is no error: the module is compiled.
    ///
    /// The compiler's warnings ([`Vm::warnings`]) are not kept.
    pub fn load_cached(
        &mut self,
        name: &str,
        source: &str,
        dir: &Path,
        options: &str,
    ) -> Result<bool> {
        let start = std::time::Instant::now();
        let key = self.cache_key(name, source, options);
        let file = {
            let mut h = Hash::new();
            h.add(name.as_bytes());
            h.add(options.as_bytes());
            dir.join(format!("{:032x}.tslcache", h.0))
        };
        if let Some(module) = std::fs::read(&file)
            .ok()
            .and_then(|bytes| self.cached_module(&bytes, key))
        {
            let timings = LoadTimings {
                decode: start.elapsed(),
                ..LoadTimings::default()
            };
            return self.load_compiled_inner(module, timings).map(|()| true);
        }
        let inputs = Arc::new(Mutex::new(Vec::new()));
        let given = std::mem::replace(&mut self.project.inputs, Inputs(Some(inputs.clone())));
        let compiled = self.compile(name, source);
        self.project.inputs = given;
        let module = compiled?;
        let compile = start.elapsed();
        let inputs = std::mem::take(&mut *inputs.lock().expect("the inputs"));
        // (The embedder's own list.)
        if let Some(list) = &self.project.inputs.0 {
            list.lock().expect("the inputs").extend(inputs.clone());
        }
        // (Best effort: see above.)
        let _ = write(&file, key, inputs, &module);
        let timings = LoadTimings {
            compile,
            ..LoadTimings::default()
        };
        self.load_compiled_inner(module, timings).map(|()| false)
    }

    /// What a cached module depends on besides the files read.
    fn cache_key(&self, name: &str, source: &str, options: &str) -> Hash {
        let mut h = Hash::new();
        h.add(&program());
        for part in [name, source, options] {
            h.add(part.as_bytes());
        }
        for (_, f) in self.sources.iter() {
            h.add(f.name.as_bytes());
            h.add(f.text.as_bytes());
        }
        let p = &self.project;
        let settings = (
            &p.paths,
            &p.global_files,
            &p.jsx_import_source,
            p.skip_lib_check,
        );
        h.add(format!("{settings:?}").as_bytes());
        h.add(&crate::binary::host_sig_hash(&self.host_sigs).to_le_bytes());
        // (Which modules may import them is not in the hash above.)
        for sig in &self.host_sigs {
            h.add(format!("{:?}", sig.allowed_importers).as_bytes());
        }
        h
    }

    /// The module in cache file `bytes`, if it is the one `key` names and
    /// the files it was compiled from are as they were.
    fn cached_module(&self, bytes: &[u8], key: Hash) -> Option<CompiledModule> {
        let mut r = Reader(bytes);
        if r.take(8)? != MAGIC || r.hash()? != key {
            return None;
        }
        for _ in 0..r.number()? {
            if Path::new(r.text()?).is_file() {
                return None;
            }
        }
        for _ in 0..r.number()? {
            let path = r.text()?;
            let was = r.hash()?;
            let given = self.project.file_modules.0.as_ref().and_then(|f| f(path));
            let text = match given {
                Some(text) => text,
                None => std::fs::read_to_string(path).ok()?,
            };
            if Hash::of(text.as_bytes()) != was {
                return None;
            }
        }
        // (Whole: a file cut short does not decode as another module.)
        let hash = r.hash()?;
        (Hash::of(r.0) == hash).then_some(())?;
        self.decode(r.0).ok()
    }
}

fn write(
    file: &PathBuf,
    key: Hash,
    inputs: Vec<Input>,
    module: &CompiledModule,
) -> std::io::Result<()> {
    let mut missing: Vec<String> = Vec::new();
    let mut read = Vec::new();
    for input in inputs {
        match input {
            Input::Missing(path) => missing.push(path),
            Input::Read(path, text) => read.push((path, Hash::of(text.as_bytes()))),
        }
    }
    missing.sort();
    missing.dedup();
    let mut out = MAGIC.to_vec();
    out.extend(key.0.to_le_bytes());
    out.extend((missing.len() as u32).to_le_bytes());
    for path in &missing {
        put_text(&mut out, path);
    }
    out.extend((read.len() as u32).to_le_bytes());
    for (path, hash) in &read {
        put_text(&mut out, path);
        out.extend(hash.0.to_le_bytes());
    }
    let bytes = module.to_bytes().map_err(std::io::Error::other)?;
    out.extend(Hash::of(&bytes).0.to_le_bytes());
    out.extend(bytes);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Written whole, then put in place: another process may read it.
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temp, out)?;
    std::fs::rename(&temp, file).inspect_err(|_| {
        let _ = std::fs::remove_file(&temp);
    })
}

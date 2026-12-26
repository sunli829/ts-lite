//! Hash maps for the compiler: with a hash that is fast for the small keys
//! it has (ids, types, names), not one that resists chosen keys.

/// A `HashMap` made with `default()`.
pub type HashMap<K, V> = std::collections::HashMap<K, V, rustc_hash::FxBuildHasher>;

/// A `HashSet` made with `default()`.
pub type HashSet<T> = std::collections::HashSet<T, rustc_hash::FxBuildHasher>;

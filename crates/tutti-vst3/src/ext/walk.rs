//! Private: the iterator every count + index pair of a header becomes.
//!
//! The count is read once, when the walk is made (a snapshot: the plugin's table may change while it runs). Each
//! item is `getX(index)` made when the item is asked for, an owned [`Result`]. The walk knows its length, is
//! fused, clones, and follows two rules the views share:
//!
//! - a count that is negative or above `cap` is one `Err(Malformed)` item and the end of the walk;
//! - an item that fails (the plugin declined it, or its record is malformed) is that item's `Err`, and the walk
//!   goes on: each index is an independent call, so `len()` stays the count and a caller that wants every
//!   readable item skips the errors.

use std::fmt;
use std::iter::FusedIterator;

use crate::error::{Error, ErrorKind, Operation};
use crate::events::BusChannel;

/// The most items of one table a host lists, whatever count a plugin gives.
pub(crate) const MAX_ITEMS: usize = 1 << 20;

/// A count the plugin gave, checked: `Err` is the reason it is not one.
pub(crate) fn checked_count(
    raw: i64,
    cap: usize,
    what: &'static str,
) -> Result<usize, &'static str> {
    match usize::try_from(raw) {
        Ok(count) if count <= cap => Ok(count),
        Ok(_) => Err(what),
        Err(_) => Err("the plugin counted a negative number"),
    }
}

/// An index or a bus number as the `int32` the header takes: `InvalidInput` when it does not fit.
pub(crate) fn index_raw(operation: Operation, index: u32) -> Result<i32, Error> {
    i32::try_from(index).map_err(|_| {
        Error::new(
            operation,
            ErrorKind::InvalidInput,
            "the index does not fit an int32",
        )
    })
}

/// A bus channel as the `int16` the header takes: `InvalidInput` when it does not fit.
pub(crate) fn channel_raw(operation: Operation, channel: BusChannel) -> Result<i16, Error> {
    i16::try_from(channel.get()).map_err(|_| {
        Error::new(
            operation,
            ErrorKind::InvalidInput,
            "the channel does not fit an int16",
        )
    })
}

/// What a table reads for an index: the walk owns the cursor, the source owns the plugin calls.
pub(crate) trait Source {
    /// What one index gives.
    type Item;

    /// `getX(index)` and the checks of the record.
    fn read(&mut self, index: usize) -> Result<Self::Item, Error>;
}

/// A source made of the view it reads and the state its checks carry (the ids seen so far, a bus).
pub(crate) struct Reader<'v, V, S> {
    pub(crate) view: &'v V,
    pub(crate) state: S,
}

impl<V, S: Clone> Clone for Reader<'_, V, S> {
    fn clone(&self) -> Self {
        Self {
            view: self.view,
            state: self.state.clone(),
        }
    }
}

/// The cursor over a [`Source`]. See the module docs.
pub(crate) struct Walk<S> {
    source: S,
    operation: Operation,
    next: usize,
    len: usize,
    bad_count: Option<&'static str>,
}

impl<S> Walk<S> {
    pub(crate) fn new(operation: Operation, count: Result<usize, &'static str>, source: S) -> Self {
        let (len, bad_count) = match count {
            Ok(len) => (len, None),
            Err(reason) => (0, Some(reason)),
        };
        Self {
            source,
            operation,
            next: 0,
            len,
            bad_count,
        }
    }
}

impl<S: Clone> Clone for Walk<S> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            operation: self.operation,
            next: self.next,
            len: self.len,
            bad_count: self.bad_count,
        }
    }
}

impl<S> fmt::Debug for Walk<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Walk")
            .field("next", &self.next)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl<S: Source> Iterator for Walk<S> {
    type Item = Result<S::Item, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(reason) = self.bad_count.take() {
            return Some(Err(Error::malformed(self.operation, reason)));
        }
        if self.next >= self.len {
            return None;
        }
        let index = self.next;
        self.next += 1;
        Some(self.source.read(index))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.len - self.next + usize::from(self.bad_count.is_some());
        (left, Some(left))
    }
}

impl<S: Source> ExactSizeIterator for Walk<S> {}
impl<S: Source> FusedIterator for Walk<S> {}

/// Names a table's iterator: a public struct over a [`Walk`] (of a [`Reader`] of `$view`, or of a `$source` the
/// table names whole), with `Clone`,
/// `Debug`, `ExactSizeIterator` and `FusedIterator`, whose items are `Result<$item, Error>`. The table
/// implements `Source` for the `Reader` the struct wraps.
macro_rules! walk_type {
    ($(#[$meta:meta])* $name:ident<$($lt:lifetime),+> over $source:ty => $item:ty) => {
        $(#[$meta])*
        pub struct $name<$($lt),+>($crate::ext::walk::Walk<$source>);

        impl<$($lt),+> $name<$($lt),+> {
            pub(crate) fn new(
                operation: $crate::error::Operation,
                count: ::std::result::Result<usize, &'static str>,
                source: $source,
            ) -> Self {
                Self($crate::ext::walk::Walk::new(operation, count, source))
            }
        }

        impl<$($lt),+> ::std::clone::Clone for $name<$($lt),+> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }

        impl<$($lt),+> ::std::fmt::Debug for $name<$($lt),+> {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.0).finish()
            }
        }

        impl<$($lt),+> ::std::iter::Iterator for $name<$($lt),+> {
            type Item = ::std::result::Result<$item, $crate::error::Error>;

            fn next(&mut self) -> ::std::option::Option<Self::Item> {
                self.0.next()
            }

            fn size_hint(&self) -> (usize, ::std::option::Option<usize>) {
                self.0.size_hint()
            }
        }

        impl<$($lt),+> ::std::iter::ExactSizeIterator for $name<$($lt),+> {}
        impl<$($lt),+> ::std::iter::FusedIterator for $name<$($lt),+> {}
    };
    ($(#[$meta:meta])* $name:ident over $view:ident with $state:ty => $item:ty) => {
        $(#[$meta])*
        pub struct $name<'v, 'a, C>(
            $crate::ext::walk::Walk<$crate::ext::walk::Reader<'v, $view<'a, C>, $state>>,
        );

        impl<'v, 'a, C> $name<'v, 'a, C> {
            pub(crate) fn new(
                operation: $crate::error::Operation,
                count: ::std::result::Result<usize, &'static str>,
                view: &'v $view<'a, C>,
                state: $state,
            ) -> Self {
                Self($crate::ext::walk::Walk::new(
                    operation,
                    count,
                    $crate::ext::walk::Reader { view, state },
                ))
            }
        }

        impl<C> ::std::clone::Clone for $name<'_, '_, C> {
            fn clone(&self) -> Self {
                Self(self.0.clone())
            }
        }

        impl<C> ::std::fmt::Debug for $name<'_, '_, C> {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                f.debug_tuple(stringify!($name)).field(&self.0).finish()
            }
        }

        impl<C: $crate::plugin::Main> ::std::iter::Iterator for $name<'_, '_, C> {
            type Item = ::std::result::Result<$item, $crate::error::Error>;

            fn next(&mut self) -> ::std::option::Option<Self::Item> {
                self.0.next()
            }

            fn size_hint(&self) -> (usize, ::std::option::Option<usize>) {
                self.0.size_hint()
            }
        }

        impl<C: $crate::plugin::Main> ::std::iter::ExactSizeIterator for $name<'_, '_, C> {}
        impl<C: $crate::plugin::Main> ::std::iter::FusedIterator for $name<'_, '_, C> {}
    };
}

pub(crate) use walk_type;

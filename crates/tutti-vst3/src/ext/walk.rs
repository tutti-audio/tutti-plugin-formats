//! Private: the iterator every count + index pair of a header becomes.
//!
//! The count is read once, when the walk is made (a snapshot: the plugin's table may change while it runs). Each
//! item is `getX(index)` made when the item is asked for, an owned [`Result`]. The walk knows its length, is
//! fused, and follows two rules the views share:
//!
//! - a count that is negative or above `cap` is one `Err(Malformed)` item and the end of the walk;
//! - an item the plugin *declined* (it answered `kResultFalse` for an index below the count it gave, so its table
//!   shrank) is `Err` of the plugin's refusal, and the walk then ends; an item that is *malformed* does not
//!   end it, since the next index is still the plugin's own record.

use std::fmt;
use std::iter::FusedIterator;

use crate::error::{Error, ErrorKind, Operation};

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

/// The items of one table. See the module docs.
pub(crate) struct Walk<'v, T> {
    fetch: Box<dyn FnMut(usize) -> Result<T, Error> + 'v>,
    operation: Operation,
    next: usize,
    len: usize,
    bad_count: Option<&'static str>,
}

impl<'v, T> Walk<'v, T> {
    pub(crate) fn new(
        operation: Operation,
        count: Result<usize, &'static str>,
        fetch: impl FnMut(usize) -> Result<T, Error> + 'v,
    ) -> Self {
        let (len, bad_count) = match count {
            Ok(len) => (len, None),
            Err(reason) => (0, Some(reason)),
        };
        Self {
            fetch: Box::new(fetch),
            operation,
            next: 0,
            len,
            bad_count,
        }
    }
}

impl<T> fmt::Debug for Walk<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Walk")
            .field("next", &self.next)
            .field("len", &self.len)
            .finish_non_exhaustive()
    }
}

impl<T> Iterator for Walk<'_, T> {
    type Item = Result<T, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(reason) = self.bad_count.take() {
            return Some(Err(Error::malformed(self.operation, reason)));
        }
        if self.next >= self.len {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let item = (self.fetch)(index);
        if item
            .as_ref()
            .is_err_and(|e| e.kind() != ErrorKind::Malformed)
        {
            self.len = self.next;
        }
        Some(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.len - self.next + usize::from(self.bad_count.is_some());
        (left, Some(left))
    }
}

impl<T> ExactSizeIterator for Walk<'_, T> {}
impl<T> FusedIterator for Walk<'_, T> {}

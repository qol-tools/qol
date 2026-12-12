use std::ffi::{c_void, CStr};
use std::fmt;
use std::ptr::NonNull;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LoadError {
    Missing(&'static CStr),
    Symbol {
        library: &'static CStr,
        symbol: &'static CStr,
    },
}

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(library) => {
                write!(formatter, "{} is not installed", library.to_string_lossy())
            }
            Self::Symbol { library, symbol } => write!(
                formatter,
                "{} lacks {}",
                library.to_string_lossy(),
                symbol.to_string_lossy()
            ),
        }
    }
}

pub(crate) struct Library {
    name: &'static CStr,
    handle: NonNull<c_void>,
}

impl Library {
    pub(crate) fn open(name: &'static CStr) -> Result<Self, LoadError> {
        // SAFETY: dlopen receives a NUL-terminated name; the handle is never closed, so its symbols stay valid for the process.
        let handle = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        NonNull::new(handle)
            .map(|handle| Self { name, handle })
            .ok_or(LoadError::Missing(name))
    }

    pub(crate) fn address(&self, symbol: &'static CStr) -> Result<NonNull<c_void>, LoadError> {
        // SAFETY: the handle is a live dlopen handle and the symbol name is NUL-terminated.
        let address = unsafe { libc::dlsym(self.handle.as_ptr(), symbol.as_ptr()) };
        NonNull::new(address).ok_or(LoadError::Symbol {
            library: self.name,
            symbol,
        })
    }

    pub(crate) fn function<F: Copy>(&self, symbol: &'static CStr) -> Result<F, LoadError> {
        let address = self.address(symbol)?;
        Ok(function_from(address))
    }
}

pub(crate) fn function_from<F: Copy>(address: NonNull<c_void>) -> F {
    assert_eq!(
        std::mem::size_of::<F>(),
        std::mem::size_of::<*mut c_void>(),
        "only function pointers are read from a library"
    );
    // SAFETY: F is a function pointer type of pointer size, declared from the C header of the symbol the address belongs to.
    unsafe { std::mem::transmute_copy::<*mut c_void, F>(&address.as_ptr()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_errors_name_the_library_and_the_symbol() {
        let cases = [
            (
                LoadError::Missing(c"libfoo.so.1"),
                "libfoo.so.1 is not installed",
            ),
            (
                LoadError::Symbol {
                    library: c"libfoo.so.1",
                    symbol: c"foo_bar",
                },
                "libfoo.so.1 lacks foo_bar",
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected, "error: {error:?}");
        }
    }

    #[test]
    fn a_library_that_does_not_exist_is_missing() {
        let name = c"libqol-screenshare-absent.so.0";
        assert_eq!(Library::open(name).err(), Some(LoadError::Missing(name)));
    }
}

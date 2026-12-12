/// Prints to the standard output.
#[macro_export]
macro_rules! print {
    ($($arg:tt)*) => {{
        #[allow(clippy::used_underscore_items)]
        $crate::_print(format_args!($($arg)*))
    }};
}

/// Prints to the standard output, with a newline.
#[macro_export]
macro_rules! println {
    () => ($crate::print!("\n"));
    ($($arg:tt)*) => ($crate::print!("{}\n", format_args!($($arg)*)));
}

/// Triggers a fatal kernel panic, dumping CPU state and halting the machine.
#[macro_export]
macro_rules! kernel_panic {
    ($($arg:tt)*) => {{
        #[allow(clippy::used_underscore_items)]
        $crate::_fatal_panic(format_args!($($arg)*))
    }};
}

/// Records a non-fatal kernel oops and allows the kernel to continue running.
#[macro_export]
macro_rules! kernel_oops {
    ($($arg:tt)*) => {{
        #[allow(clippy::used_underscore_items)]
        $crate::_non_fatal_panic(format_args!($($arg)*))
    }};
}

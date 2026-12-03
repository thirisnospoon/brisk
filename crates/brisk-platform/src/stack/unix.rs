/// Not used on Linux yet: the soak smoke that needs it runs on Windows.
pub fn capture(_out: &mut [usize]) -> usize {
    0
}

pub fn name(_addr: usize) -> Option<String> {
    None
}

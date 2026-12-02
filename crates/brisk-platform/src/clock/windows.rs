pub fn local_offset_secs() -> i64 {
    #[repr(C)]
    struct Tzi {
        bias: i32,
        _rest: [u8; 168],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetTimeZoneInformation(tz: *mut Tzi) -> u32;
    }
    let mut tz = Tzi { bias: 0, _rest: [0; 168] };
    // 2 = daylight time in effect: the daylight bias (at offset 168) adds to the bias.
    let r = unsafe { GetTimeZoneInformation(&mut tz) };
    let daylight = if r == 2 { i32::from_le_bytes(tz._rest[164..168].try_into().unwrap_or([0; 4])) } else { 0 };
    -i64::from(tz.bias + daylight) * 60
}

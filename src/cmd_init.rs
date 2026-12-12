pub fn cmd_init(args: &[String]) -> Result<i32, String> {
    crate::init::run(args)
}

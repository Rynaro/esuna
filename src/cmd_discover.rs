pub fn cmd_discover(args: &[String]) -> Result<i32, String> {
    crate::discover::run(args)
}

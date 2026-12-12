pub fn cmd_learn(args: &[String]) -> Result<i32, String> {
    crate::learn::run(args)
}

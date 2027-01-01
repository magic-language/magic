struct Output {
    code: i64
    stdout: str
    stderr: str
}

fn run(cmd: str, args: [str], cwd: str, env_map: Map<str, str>, stdin_text: str, timeout_ms: i64) -> Result<Output, str> needs { exec } {
    let (code, stdout, stderr) = exec_run_ex(cmd, args, cwd, env_map, stdin_text, timeout_ms)?
    return Ok(Output(code: code, stdout: stdout, stderr: stderr))
}

fn spawn(cmd: str, args: [str], cwd: str, env_map: Map<str, str>, clean_env: bool, stdin_text: str) -> Result<i64, str> needs { exec } {
    return exec_spawn(cmd, args, cwd, env_map, clean_env, stdin_text)
}

fn kill(handle: i64) -> bool needs { exec } {
    return exec_kill(handle)
}

fn wait(handle: i64, timeout_ms: i64, max_bytes: i64) -> Result<Output, str> needs { exec } {
    let (code, stdout, stderr) = exec_wait(handle, timeout_ms, max_bytes)?
    return Ok(Output(code: code, stdout: stdout, stderr: stderr))
}

fn exec_run_ctx(ctx: Context, program: str, args: [str], cwd: str, env: Map<str, str>, stdin_data: str) -> Result<Output, str> needs { proc, clock, async } {
    let (code, stdout, stderr) = exec_run_ctx(ctx, program, args, cwd, env, stdin_data)?
    return Ok(Output(code: code, stdout: stdout, stderr: stderr))
}

fn exec_kill(handle: i64) -> Result<bool, str> needs { proc } {
    return proc_exec_kill(handle)
}

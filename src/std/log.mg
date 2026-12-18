fn write(level: str, event: str, fields: Map<str, str>) -> Result<i64, str> needs { io } {
    if level != "debug" and level != "info" and level != "warn" and level != "error" {
        return Err("invalid log level")
    }
    return eprint("{\"level\":" + json_encode(level) + ",\"event\":" + json_encode(event) + ",\"fields\":" + json_encode(fields) + "}")
}

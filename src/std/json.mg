fn valid(s: str) -> bool {
    return json_valid(s)
}

fn escape(s: str) -> str {
    return json_escape(s)
}

fn parse_str(raw: str) -> Result<str, str> {
    return json_parse_str(raw)
}

fn get_str(obj: str, key: str) -> Result<str, str> {
    return json_get_str(obj, key)
}

fn get_i64(obj: str, key: str) -> Result<i64, str> {
    return json_get_i64(obj, key)
}

fn get_bool(obj: str, key: str) -> Result<bool, str> {
    return json_get_bool(obj, key)
}

fn get_raw(obj: str, key: str) -> Result<str, str> {
    return json_get_raw(obj, key)
}

fn array_items(arr: str) -> Result<[str], str> {
    return json_array_items(arr)
}

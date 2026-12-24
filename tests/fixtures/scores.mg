struct Score {
    name: str
    points: i64
}

enum Row {
    Entry(Score)
    Blank
    Invalid
}

fn parse_row(line: str) -> Row {
    if line.trim() == "" {
        return Row.Blank
    }
    let fields = line.split(",")
    let name = fields[0].trim()
    if fields.len() != 2 or name == "" {
        return Row.Invalid
    }
    match fields[1].trim().parse_i64() {
        Some(n) {
            return Row.Entry(Score(name: name, points: n))
        }
        None {
            return Row.Invalid
        }
    }
}

fn higher(a: Score, b: Score) -> bool {
    if a.points == b.points {
        return a.name < b.name
    }
    return a.points > b.points
}

fn standings(text: str) -> Result<[Score], str> {
    let mut rows: [Score] = []
    let mut number = 0
    for line in text.lines() {
        number = number + 1
        match parse_row(line) {
            Entry(score) {
                rows.push(score)
            }
            Blank {
                continue
            }
            Invalid {
                return Err(f"line {number} expected name,points")
            }
        }
    }
    rows.sort_by(higher)
    return Ok(rows)
}

fn run_board() -> Result<u8, str> needs { io } {
    let options = args()?
    if options.len() > 1 or options.len() == 1 and options[0] != "--names" {
        return Err("usage: scores [--names]")
    }
    let rows = standings(read_stdin()?)?
    for score in rows {
        if options.len() == 1 {
            print(score.name)
        } else {
            print(score.points, score.name)
        }
    }
    return Ok(0)
}

fn main() needs { io } {
    match run_board() {
        Ok(status) {
            exit(status)
        }
        Err(message) {
            eprint(message)
            exit(2)
        }
    }
}

test "ties sort by name and negative scores count" {
    match standings("Mia,-1\r\n\nZoë,8\nAda,8\n") {
        Ok(rows) {
            assert rows.len() == 3
            assert rows[0].name == "Ada"
            assert rows[2].points == -1
        }
        Err(message) {
            assert false
        }
    }
}

test "invalid input identifies the row" {
    assert standings("Leo,12\nAli,x") == Err("line 2 expected name,points")
}

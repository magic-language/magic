# Chapter 4: Memory Without GC or Lifetimes

Most languages force a painful trade-off. Go and Java give you a garbage collector, which is easy until a stop-the-world pause hits right in the middle of a request. Rust removes the GC, which is fast until you spend an afternoon fighting `'a` lifetime annotations on a graph or cache.

Magic skips both. Instead of one heavy hammer, it gives you **four simple tools**, each matching a real pattern you write every day.

## 1. Arenas: A Scratchpad You Rip Off and Throw Away

Think of an `arena { ... }` block as a paper scratchpad. While you are inside the block, `arena.slice(n, init)` grabs space by bumping one pointer  -  zero `malloc`, zero `free`, zero syscalls. When the block ends, Magic rips off the whole page in one instant.

To stop dangling pointers, the compiler checks one rule: **nothing allocated on the scratchpad may leave the `arena { ... }` block.**

```magic
fn dot_product(n: i64) -> i64 {
    arena {
        let mut xs = arena.slice(n, 2)
        let mut ys = arena.slice(n, 3)
        let mut total = 0
        for i in 0..n {
            xs[i] = i + 1
            total += xs[i] * ys[i]
        }
        return total
    }
}

test "arena computes and discards scratch memory" {
    assert dot_product(4) == 30
}
```

Try returning the arena slice itself, and the region checker stops you before the program ever runs:

```magic-fail
fn leak_scratch(n: i64) -> [i64] {
    arena {
        let xs = arena.slice(n, 0)
        return xs
    }
}
```

`magic check` rejects this immediately with `[arena_escape]`. Plain numbers and booleans can leave an arena; scratch slices cannot.

## 2. `Pool<T>`: Hotel Room Keys Instead of Raw Pointers

What about long-lived objects that reference each other  -  game entities, open sessions, graph nodes, or cached jobs? In Rust, cyclic references fight the borrow checker. In C, raw pointers dangle after a delete.

Magic solves this with `Pool<T>` and `Id<T>`. Picture a hotel with fixed rooms:

- `pool.insert(val)` checks a guest into a free room and hands you a keycard `Id<T>` containing `(index, gen)`  -  room number plus stay number.
- `pool.remove(id)` checks the guest out and bumps the room's generation number.
- If someone later tries to unlock the door with the old keycard  -  even after a new guest moves into the exact same room  -  the generation number does not match, so `pool.get(old_id)` safely returns `None`.

```magic
struct Player {
    name: str
    hp: i64
}

test "pool catches stale keys after slot reuse" {
    let mut room: Pool<Player> = Pool.new(2)
    let id1 = match room.insert(Player(name: "ada", hp: 100)) {
        Some(id) => id
        None => return
    }
    let _ = room.remove(id1)
    let id2 = match room.insert(Player(name: "grace", hp: 120)) {
        Some(id) => id
        None => return
    }
    assert id2.index == id1.index
    assert id2.gen > id1.gen
    assert room.get(id1).is_none()
    assert room.get(id2).is_some()
}
```

No lifetimes, no GC scanning, no use-after-free.

## 3. Perceus Reference Counting & In-Place Reuse

For ordinary heap values like lists, maps, and longer strings, native Magic uses **Perceus-style reference counting**. The compiler inserts drops right after a value's last use  -  deterministic cleanup with zero GC pauses.

Even better: when you append to a string with `+=` and its reference count is `1` (meaning nobody else shares it), Magic mutates the buffer **in place** instead of allocating a brand-new copy. For building large outputs in a loop, `StrBuf` gives you an explicit growable buffer with linear time and flat memory:

```magic
fn make_lines(count: i64) -> str {
    let mut sb = StrBuf.new(count * 8)
    for i in 0..count {
        sb.push("item-")
        sb.push_i64(i)
        sb.push("\n")
    }
    return sb.to_str()
}

test "StrBuf builds output in linear time" {
    assert make_lines(3) == "item-0\nitem-1\nitem-2\n"
}
```

## 4. 24-Byte Small String Optimization (SSO)

Most strings in real apps are short: usernames, JSON keys, HTTP methods, status codes, UUID prefixes. In native builds, Magic packs any string up to **24 bytes** directly inside the stack value itself.

- Zero `malloc` calls.
- Zero `free` calls.
- Zero reference-count increments or decrements.

Passing `"application/json"` or `"GET"` around costs the same as copying a few CPU registers.

## Which Tool Should I Reach For?

| Situation | Use |
| --- | --- |
| Temporary buffers inside one request or algorithm | `arena { ... }` + `arena.slice` |
| Long-lived entities, sessions, or graphs | `Pool<T>` + `Id<T>` |
| Building large text or logs in loops | `StrBuf` or Perceus `+=` |
| Everyday short strings and values | Plain `str` (24-byte SSO) |

## Working with views and inline records

`BytesView` and `StrView` borrow backing storage. Subviews share it, and a
view cannot outlive it. UTF-8 view offsets are byte offsets, and text slice
boundaries must land on code point boundaries. Use `to_owned()` when a value
must outlive the borrow.

`value struct` and fixed arrays `[T; N]` store eligible fields inline. They
copy by value, so editing one copy leaves the other copy independent.
`readonly` prevents mutation through a parameter. `noalias readonly` also
promises no overlap with storage reached through other arguments. The
[log analyzer](../../examples/log_analyzer_cli.mg) scans record views and
keeps its three counters in an inline array.

Next: [Chapter 5: Linear Types](ch05-linear-types.md).

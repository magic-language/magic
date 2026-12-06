fn sort<T>(mut xs: [T]) {
    let mut end = xs.len()
    let mut root = end / 2
    while end > 1 {
        if root > 0 {
            root = root - 1
        } else {
            end = end - 1
            let first = xs[0]
            xs[0] = xs[end]
            xs[end] = first
        }
        let mut pos = root
        let value = xs[pos]
        while pos < end / 2 {
            let mut child = pos * 2 + 1
            if child + 1 < end and less(xs[child], xs[child + 1]) {
                child = child + 1
            }
            if not less(value, xs[child]) {
                break
            }
            xs[pos] = xs[child]
            pos = child
        }
        xs[pos] = value
    }
}

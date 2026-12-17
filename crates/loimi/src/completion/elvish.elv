use str
set edit:completion:arg-completer[loimi] = {|@words|
    var choices = [
@TABLE@
    ]
    var command = loimi
    var option = ''
    var position = 1
    for word $words[1..-1] {
        if (not-eq $option '') {
            set option = ''
            continue
        }
        var key = $command' '$word
        if (str:has-prefix $word -) {
            if (has-key $choices $key) { set option = $key }
        } elif (has-value $choices[$command] $word) {
            set command = $key
        } else {
            set position = (+ $position 1)
        }
    }
    if (not-eq $option '') {
        var items = $choices[$option]
        if (has-value $items ':file') {
            edit:complete-filename $words[-1]
        } elif (has-value $items ':dir') {
            edit:complete-dirname $words[-1]
        } else {
            all $items
        }
    } else {
        all $choices[$command]
        var key = $command' #'$position
        if (has-key $choices $key) { all $choices[$key] }
    }
}

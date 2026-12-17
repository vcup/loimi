# Match the command path and, for positional values, the next argument index.
function __loimi_at
    set -l index $argv[1]
    set -l words loimi
    set -l skip 0
    for word in (commandline -opc)[2..]
        if test $skip -eq 1
            set skip 0
        else if contains -- "$word" @OPTIONS@
            set skip 1
        else if not string match -q -- '-*' "$word"
            set -a words "$word"
        end
    end
    set -l size (math (count $argv) - 1)
    if test $index -ne 0; and test (count $words) -ne (math $size + $index - 1)
        return 1
    end
    test (string join " " -- $words[1..$size]) = (string join " " -- $argv[2..])
end

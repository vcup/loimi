# Assign the matching row to the caller’s local array, including empty rows.
_loimi_choices() {
    case "$1" in
@TABLE@
        *) return 1 ;;
    esac
}

_loimi() {
    local command=loimi option= position=1 i word candidate
    local cur="${COMP_WORDS[COMP_CWORD]}"
    local -a items=() values=()
    COMPREPLY=()
    for ((i=1; i<COMP_CWORD; i++)); do
        word=${COMP_WORDS[i]}
        if [[ $option ]]; then
            [[ $word == = ]] || option=
        elif [[ $word == -* ]]; then
            if _loimi_choices "$command $word"; then option="$command $word"; fi
        elif [[ $word != *" "* && $word != "#"* ]] && _loimi_choices "$command $word"; then
            command+=" $word"
        else
            ((position++))
        fi
    done
    if [[ $option ]]; then
        _loimi_choices "$option"
        case ${items[0]-} in
            :file|:dir)
                compopt -o filenames 2>/dev/null || :
                local mode=-f
                [[ ${items[0]} == :dir ]] && mode=-d
                mapfile -t COMPREPLY < <(compgen "$mode" -- "$cur")
                return 0
                ;;
        esac
        values=("${items[@]}")
    else
        _loimi_choices "$command"
        values=("${items[@]}")
        if _loimi_choices "$command #$position"; then values+=("${items[@]}"); fi
    fi
    for candidate in "${values[@]}"; do
        if [[ $candidate == "$cur"* ]]; then COMPREPLY+=("$candidate"); fi
    done
}
complete -F _loimi loimi

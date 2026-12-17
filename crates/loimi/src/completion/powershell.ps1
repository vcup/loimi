Register-ArgumentCompleter -Native -CommandName loimi -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $choices = @{
@TABLE@
    }
    $command = 'loimi'
    $option = $null
    $position = 1
    foreach ($element in $commandAst.CommandElements | Select-Object -Skip 1) {
        if ($element.Extent.EndOffset -gt ($cursorPosition - $wordToComplete.Length)) { break }
        if ($option) { $option = $null; continue }
        $word = $element.Extent.Text
        $key = "$command $word"
        if ($word.StartsWith('-')) {
            if ($choices.ContainsKey($key)) { $option = $key }
        } elseif ($choices[$command] -ccontains $word) {
            $command = $key
        } else {
            $position++
        }
    }
    if ($option) {
        $items = $choices[$option]
        if ($items -contains ':file' -or $items -contains ':dir') {
            [System.Management.Automation.CompletionCompleters]::CompleteFilename($wordToComplete) |
                Where-Object { $items -contains ':file' -or $_.ResultType -eq 'ProviderContainer' }
            return
        }
    } else {
        $items = $choices[$command] + $choices["$command #$position"]
    }
    foreach ($item in $items) {
        if ($item -and $item.StartsWith($wordToComplete, [StringComparison]::OrdinalIgnoreCase)) {
            $item
        }
    }
}

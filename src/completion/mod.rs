pub fn generate_completion(shell: &str) -> &'static str {
    // eq_ignore_ascii_case chain: no lowercase allocation, and the
    // scripts are static literals, so nothing is copied either.
    if shell.eq_ignore_ascii_case("bash") {
        generate_bash()
    } else if shell.eq_ignore_ascii_case("zsh") {
        generate_zsh()
    } else if shell.eq_ignore_ascii_case("fish") {
        generate_fish()
    } else if shell.eq_ignore_ascii_case("powershell") || shell.eq_ignore_ascii_case("pwsh") {
        generate_powershell()
    } else {
        "# Unknown shell. Supported: bash, zsh, fish, powershell"
    }
}

fn generate_bash() -> &'static str {
    r#"_omni_fetch_completions() {
    local cur prev opts
    COMPREPLY=()
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"

    opts="-h --help -V --version -l --logo --logo-mini --logo-top --logo-file --border --border-title --nerd --nerd-only -j --json --export --no-color --privacy --no-privacy -T --timing --no-cache -t --theme --list-themes --gradient --completion -f --fast -a --all -p --preset --list-presets -m --modules --exclude --list-modules --list-logos --network --media --git --quotes-file -i --image --image-cols --image-rows --image-protocol -c --config --check-config --print-config-schema --gen-config --gen-config-force --show-errors --key-language"

    case "$prev" in
        -t|--theme)
            COMPREPLY=( $(compgen -W "catppuccin tokyo-night nord gruvbox dracula rose-pine" -- "$cur") )
            return 0
            ;;
        --gradient)
            COMPREPLY=( $(compgen -W "rainbow sunset cyberpunk synthwave fire ice matrix dracula" -- "$cur") )
            return 0
            ;;
        -p|--preset)
            COMPREPLY=( $(compgen -W "minimal pfetch nitch paleofetch compact hardware catnap macchina sysprint neofetch modern fastfetch detailed all" -- "$cur") )
            return 0
            ;;
        --completion)
            COMPREPLY=( $(compgen -W "bash zsh fish powershell" -- "$cur") )
            return 0
            ;;
        --border-title)
            COMPREPLY=( $(compgen -W "left center right" -- "$cur") )
            return 0
            ;;
        --export)
            COMPREPLY=( $(compgen -W "svg html png jpg gif bmp ppm txt" -- "$cur") )
            return 0
            ;;
        --logo-file)
            COMPREPLY=( $(compgen -f -- "$cur") )
            return 0
            ;;
        -i|--image)
            COMPREPLY=( $(compgen -f -- "$cur") )
            return 0
            ;;
        --image-protocol)
            COMPREPLY=( $(compgen -W "auto kitty iterm2 sixel chafa none" -- "$cur") )
            return 0
            ;;
        --key-language)
            COMPREPLY=( $(compgen -W "en ru auto" -- "$cur") )
            return 0
            ;;
    esac

    if [[ "$cur" == -* ]]; then
        COMPREPLY=( $(compgen -W "$opts" -- "$cur") )
        return 0
    fi
}
complete -F _omni_fetch_completions omni-fetch
"#
}

fn generate_zsh() -> &'static str {
    r#"#compdef omni-fetch

_omni_fetch() {
    local -a opts
    opts=(
        '(-h --help)'{-h,--help}'[Print help]'
        '(-V --version)'{-V,--version}'[Print version]'
        '(-l --logo)'{-l,--logo}'[Logo kind]:logo:(auto none mini)'
        '--logo-mini[Use mini logo]'
        '--logo-top[Render logo on top]'
        '--logo-file[Custom ASCII logo file]:file:_files'
        '(-i --image)'{-i,--image}'[Image logo]:image file:_files'
        '--image-cols[Image width in cells]:cols:'
        '--image-rows[Image height in cells]:rows:'
        '--image-protocol[Image protocol]:protocol:(auto kitty iterm2 sixel chafa none)'
        '--border[Unicode box border]'
        '--border-title[Align border title]:align:(left center right)'
        '--nerd[Nerd Font icons]'
        '--nerd-only[Nerd Font icons only]'
        '--key-language[Key label language]:language:(en ru auto)'
        '(-j --json)'{-j,--json}'[JSON output]'
        '--export[Export by extension]:format:(svg html png jpg gif bmp ppm txt)'
        '--no-color[Disable colors]'
        '--privacy[Mask user/host, IPs, serials and home paths]'
        '--no-privacy[Override privacy from config]'
        '(-T --timing)'{-T,--timing}'[Print timings]'
        '--no-cache[Bypass /dev/shm cache]'
        '--show-errors[Explain empty or skipped modules on stderr]'
        '(-t --theme)'{-t,--theme}'[Theme]:theme:(catppuccin tokyo-night nord gruvbox dracula rose-pine)'
        '--list-themes[List themes]'
        '--gradient[Gradient logo]:gradient:(rainbow sunset cyberpunk synthwave fire ice matrix dracula)'
        '--completion[Generate shell completions]:shell:(bash zsh fish powershell)'
        '--list-logos[List embedded logos]'
        '(-f --fast)'{-f,--fast}'[Minimal module set]'
        '(-a --all)'{-a,--all}'[All modules]'
        '(-p --preset)'{-p,--preset}'[Preset layout]:preset:(minimal pfetch nitch paleofetch compact hardware catnap macchina sysprint neofetch modern fastfetch detailed all)'
        '--list-presets[List presets]'
        '(-m --modules)'{-m,--modules}'[Comma-separated module IDs]'
        '--exclude[Skip selected modules]:module IDs:'
        '--list-modules[List all module IDs]'
        '--network[Enable network modules]'
        '--media[Enable media/player modules]'
        '--git[Git status]'
        '(-c --config)'{-c,--config}'[Config path]:file:_files'
        '--check-config[Validate configuration without collecting data]'
        '--print-config-schema[Print config JSON Schema]'
        '--gen-config[Interactive config wizard]:file:_files'
    )
    _arguments -s $opts
}

_omni_fetch "$@"
"#
}

fn generate_fish() -> &'static str {
    r#"complete -c omni-fetch -s h -l help -d 'Print help'
complete -c omni-fetch -s V -l version -d 'Print version'
complete -c omni-fetch -s l -l logo -d 'Logo kind' -a 'auto none mini'
complete -c omni-fetch -l logo-mini -d 'Mini ASCII logo'
complete -c omni-fetch -l logo-top -d 'Render logo on top'
complete -c omni-fetch -l logo-file -r -d 'Custom ASCII logo file'
complete -c omni-fetch -s i -l image -r -d 'Image logo'
complete -c omni-fetch -l image-cols -r -d 'Image width in cells'
complete -c omni-fetch -l image-rows -r -d 'Image height in cells'
complete -c omni-fetch -l image-protocol -a 'auto kitty iterm2 sixel chafa none' -d 'Image protocol'
complete -c omni-fetch -l border -d 'Wrap in unicode border'
complete -c omni-fetch -l border-title -a 'left center right' -d 'Border title alignment'
complete -c omni-fetch -l nerd -d 'Prefix with Nerd Font icons'
complete -c omni-fetch -l nerd-only -d 'Show only icons'
complete -c omni-fetch -l key-language -a 'en ru auto' -d 'Key label language'
complete -c omni-fetch -s j -l json -d 'Raw JSON output'
complete -c omni-fetch -l export -a 'svg html png jpg gif bmp ppm txt' -d 'Export by extension'
complete -c omni-fetch -l no-color -d 'Disable colors'
complete -c omni-fetch -l privacy -d 'Mask user/host, IPs, serials and home paths'
complete -c omni-fetch -l no-privacy -d 'Override privacy from config'
complete -c omni-fetch -s T -l timing -d 'Print timings'
complete -c omni-fetch -l no-cache -d 'Disable /dev/shm cache'
complete -c omni-fetch -l show-errors -d 'Explain empty or skipped modules'
complete -c omni-fetch -s t -l theme -a 'catppuccin tokyo-night nord gruvbox dracula rose-pine' -d 'Color theme'
complete -c omni-fetch -l list-themes -d 'List themes'
complete -c omni-fetch -l gradient -a 'rainbow sunset cyberpunk synthwave fire ice matrix dracula' -d 'Logo gradient'
complete -c omni-fetch -l completion -a 'bash zsh fish powershell' -d 'Shell completions'
complete -c omni-fetch -s f -l fast -d 'Minimal module set'
complete -c omni-fetch -s a -l all -d 'All modules'
complete -c omni-fetch -s p -l preset -a 'minimal pfetch nitch paleofetch compact hardware catnap macchina sysprint neofetch modern fastfetch detailed all' -d 'Layout preset'
complete -c omni-fetch -l list-presets -d 'List presets'
complete -c omni-fetch -s m -l modules -d 'Module IDs'
complete -c omni-fetch -l exclude -r -f -d 'Skip selected module IDs'
complete -c omni-fetch -l list-modules -d 'List modules'
complete -c omni-fetch -l list-logos -d 'List embedded logos'
complete -c omni-fetch -l network -d 'Enable network modules'
complete -c omni-fetch -l media -d 'Enable media/player modules'
complete -c omni-fetch -l git -d 'Git stats'
complete -c omni-fetch -s c -l config -r -d 'Config file'
complete -c omni-fetch -l check-config -d 'Validate configuration without collecting data'
complete -c omni-fetch -l print-config-schema -d 'Print config JSON Schema'
complete -c omni-fetch -l gen-config -d 'Interactive config wizard'
"#
}

fn generate_powershell() -> &'static str {
    r#"Register-ArgumentCompleter -CommandName omni-fetch -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $opts = @(
        '-h', '--help', '-V', '--version', '-l', '--logo', '--logo-mini',
        '--logo-top', '--logo-file', '--border', '--border-title', '--nerd', '--nerd-only',
        '-j', '--json', '--export', '--no-color', '--privacy', '--no-privacy',
        '-T', '--timing', '--no-cache', '-t', '--theme', '--list-themes',
        '--list-logos', '--gradient', '--completion', '-f', '--fast', '-a',
        '--all', '-p', '--preset', '--list-presets', '-m', '--modules',
        '--exclude', '--list-modules', '--network', '--media', '--git', '--quotes-file',
        '-i', '--image', '--image-cols', '--image-rows', '--image-protocol',
        '-c', '--config', '--check-config', '--print-config-schema', '--gen-config',
        '--gen-config-force', '--show-errors', '--key-language'
    )
    $values = @{
        '--theme' = @('catppuccin', 'tokyo-night', 'nord', 'gruvbox', 'dracula', 'rose-pine')
        '--gradient' = @('rainbow', 'sunset', 'cyberpunk', 'synthwave', 'fire', 'ice', 'matrix', 'dracula')
        '--preset' = @('minimal', 'pfetch', 'nitch', 'paleofetch', 'compact', 'hardware', 'catnap', 'macchina', 'sysprint', 'neofetch', 'modern', 'fastfetch', 'detailed', 'all')
        '--completion' = @('bash', 'zsh', 'fish', 'powershell')
        '--export' = @('svg', 'html', 'png', 'jpg', 'gif', 'bmp', 'ppm', 'txt')
        '--image-protocol' = @('auto', 'kitty', 'iterm2', 'sixel', 'chafa', 'none')
        '--key-language' = @('en', 'ru', 'auto')
        '--border-title' = @('left', 'center', 'right')
        '--logo' = @('auto', 'none', 'mini')
    }
    $tokens = $commandAst.CommandElements
    $prev = if ($tokens.Count -ge 2) { $tokens[$tokens.Count - 2].Value } else { '' }
    $candidates = if ($values.ContainsKey($prev)) { $values[$prev] } else { $opts }
    $candidates |
        Where-Object { $_ -like "$wordToComplete*" } |
        ForEach-Object {
            [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
        }
}
"#
}

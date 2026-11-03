function Set-WindowsExecutableIntegrity {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory = $true)]
        [string]$LiteralPath
    )

    if ($env:OS -ne 'Windows_NT') {
        return
    }

    $executable = Get-Item -LiteralPath $LiteralPath -ErrorAction Stop
    if ($executable.PSIsContainer -or $executable.Extension -ine '.exe') {
        throw "Expected an executable file: $LiteralPath"
    }

    # Exported apps must run with normal user integrity. Never change the
    # inherited labels of build directories, sandbox roots, or user data.
    & "$env:WINDIR\System32\icacls.exe" $executable.FullName /setintegritylevel M
    if ($LASTEXITCODE -ne 0) {
        throw "Cannot prepare $($executable.FullName) for normal desktop use. Run packaging from a normal Windows terminal."
    }
}

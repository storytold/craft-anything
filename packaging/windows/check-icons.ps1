<#
.SYNOPSIS
  Check MSI icon references without building or installing Craft Anything.

.DESCRIPTION
  ICE50 requires advertised shortcut icon identifiers to have the target file's extension.
  Windows Installer uses those identifiers as cached filenames; extensionless identifiers
  can display a generic document icon even when the ICO data and application are valid.
#>
param(
  [string] $WxsPath = (Join-Path $PSScriptRoot 'craft-anything.wxs')
)

$ErrorActionPreference = 'Stop'

[xml] $Wxs = Get-Content -LiteralPath $WxsPath -Raw

$WixNamespace = 'http://wixtoolset.org/schemas/v4/wxs'
if ($Wxs.DocumentElement.NamespaceURI -ne $WixNamespace) {
  throw "Unexpected XML namespace '$($Wxs.DocumentElement.NamespaceURI)'. Expected '$WixNamespace'."
}

$Ns = [Xml.XmlNamespaceManager]::new($Wxs.NameTable)
$Ns.AddNamespace('w', $WixNamespace)

# WiX/MSI identifiers are case-sensitive.
$Icons = [System.Collections.Hashtable]::new([System.StringComparer]::Ordinal)
foreach ($icon in $Wxs.SelectNodes('//w:Icon', $Ns)) {
  $iconId = $icon.GetAttribute('Id')
  if (-not [string]::IsNullOrWhiteSpace($iconId)) {
    $Icons[$iconId] = $icon
  }
}

# Match advertised shortcuts inside <File> or <Component>, supporting both "yes" and "true".
$shortcutXPath = '//w:File/w:Shortcut[@Advertise="yes" or @Advertise="true"] | //w:Component/w:Shortcut[@Advertise="yes" or @Advertise="true"]'
$shortcuts = $Wxs.SelectNodes($shortcutXPath, $Ns)

foreach ($shortcut in $shortcuts) {
  $id = $shortcut.GetAttribute('Id')

  # Icon attribute is optional on <Shortcut>; skip only if omitted entirely.
  if (-not $shortcut.HasAttribute('Icon')) {
    continue
  }

  $iconId = $shortcut.GetAttribute('Icon')
  if ([string]::IsNullOrWhiteSpace($iconId)) {
    throw "Advertised shortcut '$id' has an empty Icon attribute."
  }

  if (-not $Icons.ContainsKey($iconId)) {
    throw "Advertised shortcut '$id' references missing icon '$iconId'."
  }

  $parent = $shortcut.ParentNode
  if ($parent.LocalName -eq 'File') {
    $file = $parent
  }
  else {
    # Resolve KeyPath file inside <Component>, falling back to the first <File>.
    $file = $parent.SelectSingleNode('w:File[@KeyPath="yes" or @KeyPath="true"]', $Ns)
    if (-not $file) {
      $file = $parent.SelectSingleNode('w:File[1]', $Ns)
    }
  }

  if (-not $file) {
    throw "Advertised shortcut '$id' has no target <File> element in its component."
  }

  $fileName = if ($file.HasAttribute('Name')) { $file.GetAttribute('Name') } else { $file.GetAttribute('Source') }
  if ([string]::IsNullOrWhiteSpace($fileName)) {
    throw "Target <File> for advertised shortcut '$id' is missing both Name and Source attributes."
  }

  # Source paths use Windows separators even when this check runs on Linux in packaging-lint.
  $fileName = ($fileName -split '[\\/]')[-1]

  if ($fileName -match '[\$!]\([^)]+\)$' -or $iconId -match '[\$!]\([^)]+\)$') {
    Write-Warning "Skipping ICE50 extension check for shortcut '$id': unresolved WiX variable in '$fileName' or '$iconId'."
    continue
  }

  $iconExtension = [IO.Path]::GetExtension($iconId)
  $targetExtension = [IO.Path]::GetExtension($fileName)

  if ([string]::IsNullOrEmpty($targetExtension)) {
    if (-not [string]::IsNullOrEmpty($iconExtension)) {
      throw "Advertised shortcut '$id' icon '$iconId' must not have an extension when target '$fileName' has none (ICE50)."
    }
  }
  elseif ($iconExtension -ne $targetExtension) {
    throw "Advertised shortcut '$id' icon '$iconId' must match target '$fileName' extension '$targetExtension' (ICE50)."
  }
}

$arpIcons = $Wxs.SelectNodes('//w:Property[@Id="ARPPRODUCTICON"]', $Ns)
foreach ($arpIcon in $arpIcons) {
  $arpValue = if ($arpIcon.HasAttribute('Value')) {
    $arpIcon.GetAttribute('Value')
  }
  else {
    $arpIcon.InnerText.Trim()
  }

  if ([string]::IsNullOrWhiteSpace($arpValue) -or -not $Icons.ContainsKey($arpValue)) {
    throw "ARPPRODUCTICON references missing icon '$arpValue'."
  }
}

if ($shortcuts.Count -eq 0 -and $arpIcons.Count -eq 0) {
  Write-Warning "No advertised shortcuts or ARPPRODUCTICON properties found in '$WxsPath'."
}

Write-Output 'Windows shortcut icon references ok'

# Dumps the UI Automation tree of a window and tries to operate the button and slider through UIA patterns.
param([string]$Title = "M0c spike", [switch]$Operate)
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]
$root = $A::RootElement
$cond = New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $Title)
$win = $root.FindFirst([System.Windows.Automation.TreeScope]::Children, $cond)
if (-not $win) { Write-Output "window '$Title' not found"; exit 1 }
$walker = [System.Windows.Automation.TreeWalker]::RawViewWalker
function Dump($el, $depth) {
  $c = $el.Current
  $pats = ($el.GetSupportedPatterns() | ForEach-Object { $_.ProgrammaticName -replace 'PatternIdentifiers.Pattern','' }) -join ','
  $extra = ""
  try { $rv = $el.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern); $extra += " range=[$($rv.Current.Minimum)..$($rv.Current.Maximum)] value=$($rv.Current.Value) small=$($rv.Current.SmallChange)" } catch {}
  try { $t = $el.GetCurrentPattern([System.Windows.Automation.TogglePattern]::Pattern); $extra += " toggle=$($t.Current.ToggleState)" } catch {}
  Write-Output ("{0}{1} name='{2}' class='{3}' focusable={4} enabled={5} offscreen={6} patterns=[{7}]{8}" -f ('  ' * $depth), ($c.ControlType.ProgrammaticName -replace 'ControlType.',''), $c.Name, $c.ClassName, $c.IsKeyboardFocusable, $c.IsEnabled, $c.IsOffscreen, $pats, $extra)
  $ch = $walker.GetFirstChild($el)
  while ($ch) { Dump $ch ($depth + 1); $ch = $walker.GetNextSibling($ch) }
}
Dump $win 0
if ($Operate) {
  $find = { param($n) $win.FindFirst([System.Windows.Automation.TreeScope]::Descendants, (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $n))) }
  $b = & $find "Click me (0)"
  if ($b) { try { $b.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); Write-Output "OPERATE button: Invoke() ok" } catch { Write-Output "OPERATE button: Invoke failed: $($_.Exception.Message)" } } else { Write-Output "OPERATE button: not found by name" }
  $s = & $find "Volume"
  if ($s) {
    try { $rv = $s.GetCurrentPattern([System.Windows.Automation.RangeValuePattern]::Pattern); Write-Output "OPERATE slider before=$($rv.Current.Value)"; $rv.SetValue(80); Start-Sleep -m 300; Write-Output "OPERATE slider SetValue(80) -> now=$($rv.Current.Value)" } catch { Write-Output "OPERATE slider failed: $($_.Exception.Message)" }
  } else { Write-Output "OPERATE slider: not found by name" }
}

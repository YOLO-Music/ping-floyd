# Dumps the demo window's UI Automation tree and operates each widget through UIA patterns.
# Run by tests/uia.rs (ignored by default); exits 1 and prints FAIL lines when something is wrong.
param([string]$Title = "Widgets demo")
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$A = [System.Windows.Automation.AutomationElement]
$win = $A::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $Title)))
if (-not $win) { Write-Output "FAIL window '$Title' not found"; exit 1 }
$fail = 0
function Check($ok, $msg) { if ($ok) { Write-Output "ok   $msg" } else { Write-Output "FAIL $msg"; $script:fail = 1 } }
function Find($name, $type) {
  $c = New-Object System.Windows.Automation.AndCondition((New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $name)), (New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, $type)))
  $win.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
}
$CT = [System.Windows.Automation.ControlType]
$RV = [System.Windows.Automation.RangeValuePattern]::Pattern
$VP = [System.Windows.Automation.ValuePattern]::Pattern
$SI = [System.Windows.Automation.SelectionItemPattern]::Pattern

# slider: role, name, range, SetValue
$s = Find "Volume" $CT::Slider
Check ($null -ne $s) "slider 'Volume' exposed with role Slider"
if ($s) {
  $rv = $s.GetCurrentPattern($RV)
  Check ($rv.Current.Minimum -eq 0 -and $rv.Current.Maximum -eq 100 -and $rv.Current.Value -eq 50) "slider range 0..100 value 50"
  $rv.SetValue(80); Start-Sleep -m 400
  Check ($rv.Current.Value -eq 80) "slider SetValue(80) -> $($rv.Current.Value)"
}

# plain list: role, names, position in set, selection
$l = Find "Presets" $CT::List
Check ($null -ne $l) "list 'Presets' exposed with role List"
$item = Find "Crunch" $CT::ListItem
Check ($null -ne $item) "list item 'Crunch' exposed with role ListItem"
if ($item) {
  $item.GetCurrentPattern($SI).Select(); Start-Sleep -m 400
  Check ($item.GetCurrentPattern($SI).Current.IsSelected) "list item Select() selects it"
}

# virtual list: only visible rows exist, with names
$v = Find "Rows" $CT::List
Check ($null -ne $v) "virtual list 'Rows' exposed with role List"
$r0 = Find "Row 0" $CT::ListItem
Check ($null -ne $r0) "virtual list row 'Row 0' exposed"
if ($r0) { $r0.GetCurrentPattern($SI).Select(); Start-Sleep -m 400; Check ($r0.GetCurrentPattern($SI).Current.IsSelected) "virtual row Select() selects it" }
$rows = $v.FindAll([System.Windows.Automation.TreeScope]::Descendants, (New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, $CT::ListItem)))
Check ($rows.Count -gt 0 -and $rows.Count -lt 100) "virtual list builds only visible rows ($($rows.Count) of 5000)"

# text field: role, name, value
$t = Find "Name" $CT::Edit
Check ($null -ne $t) "text field 'Name' exposed with role Edit"
if ($t) { Check ($null -ne $t.GetCurrentPattern($VP)) "text field supports Value" }
exit $fail

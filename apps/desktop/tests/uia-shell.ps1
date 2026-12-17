# Drives the app shell through UI Automation: the room view must expose the Channels list, the Messages list and the
# Message box, and a message typed there must come back in the list. Run by tests/uia.rs (ignored by default).
param([string]$Title = "Ping Floyd Next", [string]$Text = "hello from uia", [string]$Mode = "room")
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Windows.Forms
# Windows keeps a new process in the background; pressing Alt first lets this script bring the window to the front,
# which SendKeys needs.
Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public class Fg { [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, uint f, UIntPtr e); }
'@
function Bring-ToFront($win) {
  [Fg]::keybd_event(0x12, 0, 0, [UIntPtr]::Zero); [Fg]::keybd_event(0x12, 0, 2, [UIntPtr]::Zero)
  [void][Fg]::SetForegroundWindow([IntPtr]$win.Current.NativeWindowHandle); Start-Sleep -m 400
}
$A = [System.Windows.Automation.AutomationElement]
$CT = [System.Windows.Automation.ControlType]
$win = $null
for ($i = 0; $i -lt 40 -and -not $win; $i++) {
  # in a room the title is "<room> - Ping Floyd Next", on the join screen just the app's name
  $win = $A::RootElement.FindAll([System.Windows.Automation.TreeScope]::Children, [System.Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -eq $Title -or $_.Current.Name -like "* - $Title" } | Select-Object -First 1
  if (-not $win) { Start-Sleep -m 500 }
}
if (-not $win) { Write-Output "FAIL window '$Title' not found"; exit 1 }
$fail = 0
function Check($ok, $msg) { if ($ok) { Write-Output "ok   $msg" } else { Write-Output "FAIL $msg"; $script:fail = 1 } }
function Find($name, $type, $scope = $win) {
  $c = New-Object System.Windows.Automation.AndCondition((New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $name)), (New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, $type)))
  $scope.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
}
function Wait-For($name, $type) {
  for ($i = 0; $i -lt 40; $i++) { $e = Find $name $type; if ($e) { return $e }; Start-Sleep -m 500 }
  return $null
}
if ($Mode -eq "join") {
  # no saved room: the join screen shows the same update box, here in the Ready state
  $restart = Wait-For "Restart to update" $CT::Button
  Check ($null -ne $restart) "join screen offers the Restart to update button"
  Check ($null -ne (Find "Room password" $CT::Edit)) "join screen has its fields"
  exit $fail
}
# the last room opens by itself (launch-into-last-room), so the room view is what we find
$msgs = Wait-For "Messages" $CT::List
Check ($null -ne (Find "Restart to update" $CT::Button)) "room view offers the Restart to update button"
Check ($null -ne $msgs) "message list 'Messages' exposed with role List"
$box = Find "Message" $CT::Edit
Check ($null -ne $box) "message box 'Message' exposed with role Edit"
Check ($null -ne (Find "Channels" $CT::List)) "channel list 'Channels' exposed"
Check ($null -ne (Find "People" $CT::List)) "people list 'People' exposed"
if ($box) {
  Bring-ToFront $win; $box.SetFocus(); Start-Sleep -m 500
  [System.Windows.Forms.SendKeys]::SendWait($Text + "{ENTER}")
  $row = $null
  for ($i = 0; $i -lt 20 -and -not $row; $i++) {
    $all = $msgs.FindAll([System.Windows.Automation.TreeScope]::Descendants, (New-Object System.Windows.Automation.PropertyCondition($A::ControlTypeProperty, $CT::ListItem)))
    foreach ($r in $all) { if ($r.Current.Name -like "*$Text*") { $row = $r } }
    if (-not $row) { Start-Sleep -m 500 }
  }
  Check ($null -ne $row) "the sent message '$Text' appears as a list item ($($row.Current.Name))"
}
exit $fail

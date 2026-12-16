# Drives the demo window with real input: Unicode typing (CJK + emoji via SendInput) and a mouse drag A1 -> List B.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class In {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int dx, int dy, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] public struct KI { public ushort vk, scan; public uint flags, time; public IntPtr extra; public uint pad1, pad2; }
  [StructLayout(LayoutKind.Sequential)] public struct INPUT { public uint type; public KI ki; }
  [DllImport("user32.dll")] public static extern uint SendInput(uint n, INPUT[] i, int size);
  public static void Uni(char c) {
    INPUT[] a = new INPUT[2];
    a[0].type = 1; a[0].ki.scan = c; a[0].ki.flags = 4;
    a[1].type = 1; a[1].ki.scan = c; a[1].ki.flags = 4 | 2;
    SendInput(2, a, Marshal.SizeOf(typeof(INPUT)));
  }
}
"@
$A = [System.Windows.Automation.AutomationElement]
$win = $A::RootElement.FindFirst('Children', (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, 'M0c spike')))
[In]::mouse_event(0x0001,0,0,0,[UIntPtr]::Zero); $w = New-Object -ComObject WScript.Shell; $w.AppActivate("M0c spike") | Out-Null; Start-Sleep -m 700; Write-Output "rect: $($win.Current.BoundingRectangle) focusedEl: $($A::FocusedElement.Current.Name)"
function Find($n) { $win.FindFirst('Descendants', (New-Object System.Windows.Automation.PropertyCondition($A::NameProperty, $n))) }
function Center($e) { $r = $e.Current.BoundingRectangle; @([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2)) }
# 1. click the text field then type
$c = Center (Find 'IME text field'); [In]::SetCursorPos($c[0], $c[1]) | Out-Null; [In]::mouse_event(2,0,0,0,[UIntPtr]::Zero); [In]::mouse_event(4,0,0,0,[UIntPtr]::Zero); Start-Sleep -m 300
foreach ($ch in (([string]::new([char[]](0x65E5,0x672C,0x8A9E,0x20,0x4E2D,0x6587,0x20))) + [char]::ConvertFromUtf32(0x1F3B8) + [char]::ConvertFromUtf32(0x1F44D)).ToCharArray()) { [In]::Uni($ch); Start-Sleep -m 40 }
Start-Sleep -m 500
$v = (Find 'IME text field').GetCurrentPattern([System.Windows.Automation.ValuePattern]::Pattern) 2>$null
# 2. drag A1 -> List B
$s = Center (Find 'A1'); $d = Center (Find 'List B')
[In]::SetCursorPos($s[0], $s[1]) | Out-Null; Start-Sleep -m 200; [In]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
for ($i = 1; $i -le 20; $i++) { [In]::SetCursorPos([int]($s[0] + ($d[0]-$s[0])*$i/20), [int]($s[1] + ($d[1]-$s[1])*$i/20)) | Out-Null; Start-Sleep -m 30 }
Start-Sleep -m 200; [In]::mouse_event(4,0,0,0,[UIntPtr]::Zero); Start-Sleep -m 500
Write-Output "text field UIA Value: $($v.Current.Value)"

//! 录制线程独占一个浮窗。保留原生 BUTTON 的捕获、按下态和辅助功能名称，
//! 只替换绘制；不另开可能被录进去的提示窗或确认框。
use super::{
    strip::{Action, Strip},
    *,
};
use std::cell::Cell;
use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_SELECTED},
        HiDpi::GetDpiForWindow,
        Shell::{DefSubclassProc, SetWindowSubclass},
    },
};
mod paint;

// 每次录屏在独立线程上运行。回调只读 Copy 快照，不在可重入的窗口过程里借用 Source。
thread_local! {
    static VIEW: Cell<Option<Strip>> = const { Cell::new(None) };
    static CLICK: Cell<Option<Action>> = const { Cell::new(None) };
    static HOT: Cell<HWND> = const { Cell::new(null_mut()) };
}

unsafe extern "system" fn bar_proc(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let Some(view) = VIEW.get() else {
        return unsafe { DefSubclassProc(hwnd, msg, w, l) };
    };
    match msg {
        WM_MOVING => unsafe { overlay::moving(l) },
        WM_COMMAND if (1..=Action::ALL.len()).contains(&w) && l != 0 => {
            // BN_CLICKED 的通知码为零。一次消息批次只受理第一个操作。
            let action = Action::ALL[w - 1];
            if CLICK.get().is_none()
                && action.visible(view.status.phase, view.asking)
                && unsafe { GetDlgItem(hwnd, w as i32) } == l as HWND
            {
                CLICK.set(Some(action));
            }
            0
        }
        WM_CLOSE => {
            if CLICK.get().is_none() {
                CLICK.set(view.buttons()[1].map(|button| button.0));
            }
            0
        }
        WM_NCHITTEST => {
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect) } != 0
                && (l as i16 as i32) - rect.left < view.divider()
            {
                HTCAPTION as LRESULT
            } else {
                HTCLIENT as LRESULT
            }
        }
        WM_SETCURSOR if w as HWND != hwnd || l as u16 as u32 == HTCAPTION => unsafe {
            let cursor = if w as HWND == hwnd {
                IDC_SIZEALL
            } else {
                IDC_HAND
            };
            SetCursor(LoadCursorW(null_mut(), cursor));
            1
        },
        WM_ERASEBKGND => 1,
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            paint::background(dc, view);
            EndPaint(hwnd, &ps);
            0
        },
        WM_DRAWITEM if l != 0 && (1..=Action::ALL.len()).contains(&w) => {
            // SAFETY: 系统在 WM_DRAWITEM 返回前持有结构体及按钮客户区的 DC。
            let item = unsafe { &*(l as *const DRAWITEMSTRUCT) };
            let action = Action::ALL[w - 1];
            if action.visible(view.status.phase, view.asking) {
                paint::button(
                    item.hDC,
                    item.rcItem,
                    view,
                    action,
                    item.hwndItem == HOT.get(),
                    item.itemState & ODS_SELECTED != 0,
                );
            }
            1
        }
        _ => unsafe { DefSubclassProc(hwnd, msg, w, l) },
    }
}

pub(super) struct Bar {
    hwnd: HWND,
    home: RECT,
    buttons: [HWND; Action::ALL.len()],
}

impl Drop for Bar {
    fn drop(&mut self) {
        // 销毁父窗口时同时释放按钮及交给系统的圆角区域。
        unsafe {
            DestroyWindow(self.hwnd);
        }
        VIEW.set(None);
        CLICK.set(None);
        HOT.set(null_mut());
    }
}

impl Bar {
    pub fn new(d: &Display, region: Region, zh: bool) -> Result<Self> {
        let mut view = Strip {
            status: RecordingStatus::STARTING,
            zh,
            asking: false,
            dpi: (96. * d.scale).round() as u32,
        };
        let (ox, oy) = d.origin;
        let area = overlay::work_area(&RECT {
            left: ox,
            top: oy,
            right: ox + d.size.0 as i32,
            bottom: oy + d.size.1 as i32,
        })?;
        if !view.fit_dpi(area.right - area.left, area.bottom - area.top) {
            return Err(Error::Unavailable);
        }
        let (width, height) = view.size();
        let (x, y) = view
            .outside(
                region,
                (
                    area.left - ox,
                    area.top - oy,
                    area.right - ox,
                    area.bottom - oy,
                ),
            )
            .map(|(x, y)| (x + ox, y + oy))
            .unwrap_or_else(|| {
                (
                    area.left + (area.right - area.left - width) / 2,
                    (area.top + view.px(12)).min(area.bottom - height),
                )
            });
        // SAFETY: 只在本线程修改此窗口的过程。设置排除属性和布局后才可见。
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                wide("STATIC").as_ptr(),
                wide("SnapKit Recording").as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                x,
                y,
                width,
                height,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if hwnd.is_null() {
                return Err(Error::Unavailable);
            }
            let mut bar = Self {
                hwnd,
                home: RECT {
                    left: x,
                    top: y,
                    right: x + width,
                    bottom: y + height,
                },
                buttons: [null_mut(); Action::ALL.len()],
            };
            if SetWindowSubclass(hwnd, Some(bar_proc), 1, 0) == 0
                || SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) == 0
                || SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) == 0
            {
                return Err(Error::Unavailable);
            }
            for (index, button) in bar.buttons.iter_mut().enumerate() {
                *button = CreateWindowExW(
                    0,
                    wide("BUTTON").as_ptr(),
                    wide(Action::ALL[index].title(zh)).as_ptr(),
                    WS_CHILD | BS_OWNERDRAW as u32,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    (index + 1) as _,
                    null_mut(),
                    null(),
                );
                if button.is_null() {
                    return Err(Error::Unavailable);
                }
            }
            bar.display(view)?;
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            UpdateWindow(hwnd);
            bar.verify()?;
            Ok(bar)
        }
    }

    fn verify(&self) -> Result<()> {
        let mut affinity = 0;
        if unsafe {
            IsWindowVisible(self.hwnd) == 0
                || GetWindowDisplayAffinity(self.hwnd, &mut affinity) == 0
        } || affinity != WDA_EXCLUDEFROMCAPTURE
        {
            return Err(Error::Capture);
        }
        Ok(())
    }

    fn display(&self, mut view: Strip) -> Result<()> {
        overlay::fit_window(self.hwnd, &self.home, &mut view)?;
        let previous = VIEW.replace(Some(view));
        if previous == Some(view) {
            return Ok(());
        }
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        // SAFETY: HWND 只在 Bar 存活期间使用。计时变化只刷新父窗口，不重建子控件。
        unsafe {
            if previous.is_none_or(|p| p.dpi != view.dpi) {
                let (w, h) = view.size();
                let shape = CreateRoundRectRgn(0, 0, w + 1, h + 1, h, h);
                if shape.is_null() {
                    return Err(Error::Unavailable);
                }
                if SetWindowRgn(self.hwnd, shape, 1) == 0 {
                    DeleteObject(shape);
                    return Err(Error::Unavailable);
                }
            }
            if previous.is_none_or(|p| p.dpi != view.dpi || p.buttons() != view.buttons()) {
                for (hwnd, action) in self.buttons.into_iter().zip(Action::ALL) {
                    // 先取消旧按压。即使迟到的 BN_CLICKED 仍然到达，也只能对应旧动作。
                    SendMessageW(hwnd, WM_CANCELMODE, 0, 0);
                    if let Some((_, left, right)) =
                        view.buttons().into_iter().flatten().find(|b| b.0 == action)
                    {
                        let [_, top, _, bottom] = view.button_rect(left, right);
                        if SetWindowPos(
                            hwnd,
                            null_mut(),
                            left,
                            top,
                            right - left,
                            bottom - top,
                            flags | SWP_SHOWWINDOW,
                        ) == 0
                        {
                            return Err(Error::Capture);
                        }
                        InvalidateRect(hwnd, null(), 0);
                    } else {
                        ShowWindow(hwnd, SW_HIDE);
                    }
                }
            }
            InvalidateRect(self.hwnd, null(), 0);
            UpdateWindow(self.hwnd);
        }
        Ok(())
    }

    pub fn update(&self, control: &RecordingControl, status: RecordingStatus) -> Result<()> {
        // SAFETY: PeekMessage 只处理当前录制线程的消息，指针坐标转为客户区坐标。
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            self.verify()?;
            let mut view = VIEW.get().ok_or(Error::Capture)?;
            // 消费刚刚显示的界面上的命令，再更新首帧状态；保存阶段拒绝所有迟到操作。
            if let Some(action) = CLICK.take()
                && status.phase != Phase::Saving
            {
                action.apply(view.status.phase, &mut view.asking, control);
            }
            view.status = status;
            view.dpi = GetDpiForWindow(self.hwnd);
            if view.dpi == 0 {
                return Err(Error::Capture);
            }
            self.display(view)?;
            let mut point = POINT::default();
            let hot = if GetCursorPos(&mut point) != 0 && ScreenToClient(self.hwnd, &mut point) != 0
            {
                ChildWindowFromPointEx(self.hwnd, point, CWP_SKIPINVISIBLE)
            } else {
                null_mut()
            };
            if HOT.replace(hot) != hot {
                for button in self.buttons {
                    InvalidateRect(button, null(), 0);
                }
            }
        }
        Ok(())
    }
}

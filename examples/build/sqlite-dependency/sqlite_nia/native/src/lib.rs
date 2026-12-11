//! Serialized C bridge over the real bundled SQLite implementation.
use libsqlite3_sys as sql;
use std::{
	collections::HashMap,
	ffi::{c_char, c_int, c_void, CStr, CString},
	panic::{catch_unwind, AssertUnwindSafe},
	ptr,
	slice,
	sync::{Mutex, MutexGuard, OnceLock},
};

type Result<T> = std::result::Result<T, i32>;
type Guard<'a> = MutexGuard<'a, Registry>;

struct Database {
	raw: *mut sql::sqlite3,
	buffer: Vec<u8>,
}

struct Statement {
	raw: *mut sql::sqlite3_stmt,
	db: usize,
	buffer: Vec<u8>,
}

struct Registry {
	next: usize,
	dbs: HashMap<usize, Database>,
	stmts: HashMap<usize, Statement>,
}

// Raw SQLite pointers never escape the registry and are only used under its lock.
// Every connection also uses SQLITE_OPEN_FULLMUTEX.
unsafe impl Send for Registry {}

impl Registry {
	fn id(&mut self) -> Result<usize> {
		let id: usize = self.next;
		self.next = id.checked_add(1).ok_or(sql::SQLITE_FULL)?;
		Ok(id)
	}
}

fn registry() -> Result<Guard<'static>> {
	static STATE: OnceLock<Mutex<Registry>> = OnceLock::new();
	STATE.get_or_init(|| Mutex::new(Registry {
		next: 1,
		dbs: HashMap::new(),
		stmts: HashMap::new(),
	})).lock().map_err(|_| sql::SQLITE_INTERNAL)
}

fn boundary<T: Copy>(fallback: T, action: impl FnOnce() -> T) -> T {
	catch_unwind(AssertUnwindSafe(action)).unwrap_or(fallback)
}

fn status(action: impl FnOnce() -> Result<i32>) -> i32 {
	boundary(sql::SQLITE_INTERNAL, || action().unwrap_or_else(|code| code))
}

unsafe fn bytes<'a>(data: *const u8, len: usize) -> Result<&'a [u8]> {
	if len > c_int::MAX as usize {
		return Err(sql::SQLITE_TOOBIG);
	}
	if len == 0 {
		return Ok(&[]);
	}
	if data.is_null() {
		return Err(sql::SQLITE_MISUSE);
	}
	Ok(slice::from_raw_parts(data, len))
}

unsafe fn string(data: *const u8, len: usize) -> Result<CString> {
	CString::new(bytes(data, len)?).map_err(|_| sql::SQLITE_MISUSE)
}

fn db(reg: &mut Registry, handle: usize) -> Result<&mut Database> {
	let entry: &mut Database = reg.dbs.get_mut(&handle).ok_or(sql::SQLITE_MISUSE)?;
	entry.buffer.clear();
	Ok(entry)
}

fn stmt(reg: &mut Registry, handle: usize) -> Result<&mut Statement> {
	let entry: &mut Statement = reg.stmts.get_mut(&handle).ok_or(sql::SQLITE_MISUSE)?;
	entry.buffer.clear();
	Ok(entry)
}

fn index(entry: &Statement, column: i32) -> Result<()> {
	if column < 0 || column >= unsafe { sql::sqlite3_column_count(entry.raw) } {
		return Err(sql::SQLITE_RANGE);
	}
	Ok(())
}

unsafe fn output(out: *mut usize, len: *mut usize) -> Result<()> {
	if out.is_null() || len.is_null() {
		return Err(sql::SQLITE_MISUSE);
	}
	*out = 0;
	*len = 0;
	Ok(())
}

unsafe fn copy_output(value: &[u8], buffer: *mut u8, capacity: usize, out_len: *mut usize) -> Result<i32> {
	if out_len.is_null() {
		return Err(sql::SQLITE_MISUSE);
	}
	*out_len = value.len();
	if capacity < value.len() {
		return Ok(sql::SQLITE_TOOBIG);
	}
	if !value.is_empty() {
		if buffer.is_null() {
			return Err(sql::SQLITE_MISUSE);
		}
		ptr::copy_nonoverlapping(value.as_ptr(), buffer, value.len());
	}
	Ok(sql::SQLITE_OK)
}

unsafe fn column_buffer(entry: &mut Statement, column: i32) -> Result<bool> {
	index(entry, column)?;
	let kind: i32 = sql::sqlite3_column_type(entry.raw, column);
	if kind == sql::SQLITE_NULL {
		return Ok(false);
	}
	let raw: *const u8 = if kind == sql::SQLITE_BLOB {
		sql::sqlite3_column_blob(entry.raw, column).cast()
	} else {
		sql::sqlite3_column_text(entry.raw, column)
	};
	let len: i32 = sql::sqlite3_column_bytes(entry.raw, column);
	if raw.is_null() && (len > 0 || kind != sql::SQLITE_BLOB) {
		return Err(sql::SQLITE_NOMEM);
	}
	if len > 0 {
		entry.buffer.extend_from_slice(slice::from_raw_parts(raw, len as usize));
	}
	Ok(true)
}

unsafe fn name_buffer(entry: &mut Statement, column: i32) -> Result<()> {
	index(entry, column)?;
	let raw: *const c_char = sql::sqlite3_column_name(entry.raw, column);
	if raw.is_null() {
		return Err(sql::SQLITE_NOMEM);
	}
	entry.buffer.extend_from_slice(CStr::from_ptr(raw).to_bytes());
	Ok(())
}

#[no_mangle]
pub extern "C" fn sn_open(data: *const u8, len: usize, flags: i32, out: *mut usize) -> i32 {
	status(|| unsafe {
		if out.is_null() { return Err(sql::SQLITE_MISUSE); }
		*out = 0;
		let path: CString = string(data, len)?;
		let mut reg: Guard<'_> = registry()?;
		let id: usize = reg.id()?;
		reg.dbs.try_reserve(1).map_err(|_| sql::SQLITE_NOMEM)?;
		let mut raw: *mut sql::sqlite3 = ptr::null_mut();
		let base: i32 = if flags == 0 { sql::SQLITE_OPEN_READWRITE | sql::SQLITE_OPEN_CREATE } else { flags };
		let code: i32 = sql::sqlite3_open_v2(path.as_ptr(), &mut raw, (base & !sql::SQLITE_OPEN_NOMUTEX) | sql::SQLITE_OPEN_FULLMUTEX, ptr::null());
		if code != sql::SQLITE_OK {
			if !raw.is_null() { sql::sqlite3_close(raw); }
			return Ok(code);
		}
		reg.dbs.insert(id, Database { raw, buffer: Vec::new() });
		*out = id;
		Ok(sql::SQLITE_OK)
	})
}

#[no_mangle]
pub extern "C" fn sn_close(handle: usize) -> i32 {
	status(|| {
		let mut reg: Guard<'_> = registry()?;
		if !reg.dbs.contains_key(&handle) { return Err(sql::SQLITE_MISUSE); }
		if reg.stmts.values().any(|entry| entry.db == handle) { return Ok(sql::SQLITE_BUSY); }
		let raw: *mut sql::sqlite3 = db(&mut reg, handle)?.raw;
		let code: i32 = unsafe { sql::sqlite3_close(raw) };
		if code == sql::SQLITE_OK { reg.dbs.remove(&handle); }
		Ok(code)
	})
}

#[no_mangle]
pub extern "C" fn sn_exec(handle: usize, data: *const u8, len: usize) -> i32 {
	status(|| unsafe {
		let text: CString = string(data, len)?;
		let mut reg: Guard<'_> = registry()?;
		Ok(sql::sqlite3_exec(db(&mut reg, handle)?.raw, text.as_ptr(), None, ptr::null_mut(), ptr::null_mut()))
	})
}

#[no_mangle]
pub extern "C" fn sn_prepare(handle: usize, data: *const u8, len: usize, out: *mut usize) -> i32 {
	status(|| unsafe {
		if out.is_null() { return Err(sql::SQLITE_MISUSE); }
		*out = 0;
		let text: CString = string(data, len)?;
		let mut reg: Guard<'_> = registry()?;
		let id: usize = reg.id()?;
		reg.stmts.try_reserve(1).map_err(|_| sql::SQLITE_NOMEM)?;
		let raw_db: *mut sql::sqlite3 = db(&mut reg, handle)?.raw;
		let mut raw: *mut sql::sqlite3_stmt = ptr::null_mut();
		let mut tail: *const c_char = ptr::null();
		let code: i32 = sql::sqlite3_prepare_v2(raw_db, text.as_ptr(), len as i32, &mut raw, &mut tail);
		if code != sql::SQLITE_OK {
			if !raw.is_null() { sql::sqlite3_finalize(raw); }
			return Ok(code);
		}
		if raw.is_null() { return Err(sql::SQLITE_MISUSE); }
		// Compile the tail to accept whitespace/comments, never execute extra SQL.
		let mut extra: *mut sql::sqlite3_stmt = ptr::null_mut();
		let trailing: i32 = sql::sqlite3_prepare_v2(raw_db, tail, -1, &mut extra, ptr::null_mut());
		if trailing != sql::SQLITE_OK || !extra.is_null() {
			if !extra.is_null() { sql::sqlite3_finalize(extra); }
			sql::sqlite3_finalize(raw);
			return Ok(if trailing == sql::SQLITE_OK { sql::SQLITE_MISUSE } else { trailing });
		}
		reg.stmts.insert(id, Statement { raw, db: handle, buffer: Vec::new() });
		*out = id;
		Ok(sql::SQLITE_OK)
	})
}

#[no_mangle]
pub extern "C" fn sn_finalize(handle: usize) -> i32 {
	status(|| {
		let mut reg: Guard<'_> = registry()?;
		let entry: Statement = reg.stmts.remove(&handle).ok_or(sql::SQLITE_MISUSE)?;
		Ok(unsafe { sql::sqlite3_finalize(entry.raw) })
	})
}

fn statement_call(handle: usize, action: impl FnOnce(*mut sql::sqlite3_stmt) -> i32) -> i32 {
	status(|| {
		let mut reg: Guard<'_> = registry()?;
		Ok(action(stmt(&mut reg, handle)?.raw))
	})
}

#[no_mangle]
pub extern "C" fn sn_step(handle: usize) -> i32 {
	statement_call(handle, |raw| unsafe { sql::sqlite3_step(raw) })
}

#[no_mangle]
pub extern "C" fn sn_reset(handle: usize) -> i32 {
	statement_call(handle, |raw| unsafe { sql::sqlite3_reset(raw) })
}

#[no_mangle]
pub extern "C" fn sn_clear_bindings(handle: usize) -> i32 {
	statement_call(handle, |raw| unsafe { sql::sqlite3_clear_bindings(raw) })
}

#[no_mangle]
pub extern "C" fn sn_bind_null(handle: usize, index: i32) -> i32 {
	statement_call(handle, |raw| unsafe { sql::sqlite3_bind_null(raw, index) })
}

#[no_mangle]
pub extern "C" fn sn_bind_i64(handle: usize, index: i32, value: i64) -> i32 {
	statement_call(handle, |raw| unsafe { sql::sqlite3_bind_int64(raw, index, value) })
}

#[no_mangle]
pub extern "C" fn sn_bind_f64(handle: usize, index: i32, value: f64) -> i32 {
	statement_call(handle, |raw| unsafe { sql::sqlite3_bind_double(raw, index, value) })
}

fn bind_bytes(handle: usize, index: i32, data: *const u8, len: usize, text: bool) -> i32 {
	status(|| unsafe {
		let value: &[u8] = bytes(data, len)?;
		let mut reg: Guard<'_> = registry()?;
		let raw: *mut sql::sqlite3_stmt = stmt(&mut reg, handle)?.raw;
		// A non-null pointer is essential: NULL with length 0 means SQL NULL.
		let pointer: *const u8 = if value.is_empty() { b"".as_ptr() } else { value.as_ptr() };
		Ok(if text {
			sql::sqlite3_bind_text(raw, index, pointer.cast(), len as i32, sql::SQLITE_TRANSIENT())
		} else {
			sql::sqlite3_bind_blob(raw, index, pointer.cast::<c_void>(), len as i32, sql::SQLITE_TRANSIENT())
		})
	})
}

#[no_mangle]
pub extern "C" fn sn_bind_text(handle: usize, index: i32, data: *const u8, len: usize) -> i32 {
	bind_bytes(handle, index, data, len, true)
}

#[no_mangle]
pub extern "C" fn sn_bind_blob(handle: usize, index: i32, data: *const u8, len: usize) -> i32 {
	bind_bytes(handle, index, data, len, false)
}

#[no_mangle]
pub extern "C" fn sn_column_count(handle: usize) -> i32 {
	boundary(0, || {
		let mut reg: Guard<'_> = match registry() { Ok(value) => value, Err(_) => return 0 };
		match stmt(&mut reg, handle) { Ok(entry) => unsafe { sql::sqlite3_column_count(entry.raw) }, Err(_) => 0 }
	})
}

fn scalar<T: Copy>(handle: usize, column: i32, zero: T, action: impl FnOnce(*mut sql::sqlite3_stmt, i32) -> T) -> T {
	boundary(zero, || {
		let mut reg: Guard<'_> = match registry() { Ok(value) => value, Err(_) => return zero };
		let entry: &mut Statement = match stmt(&mut reg, handle) { Ok(value) => value, Err(_) => return zero };
		if index(entry, column).is_err() { return zero; }
		action(entry.raw, column)
	})
}

#[no_mangle]
pub extern "C" fn sn_column_type(handle: usize, column: i32) -> i32 {
	scalar(handle, column, 0, |raw, index| unsafe { sql::sqlite3_column_type(raw, index) })
}

#[no_mangle]
pub extern "C" fn sn_column_i64(handle: usize, column: i32) -> i64 {
	scalar(handle, column, 0, |raw, index| unsafe { sql::sqlite3_column_int64(raw, index) })
}

#[no_mangle]
pub extern "C" fn sn_column_f64(handle: usize, column: i32) -> f64 {
	scalar(handle, column, 0.0, |raw, index| unsafe { sql::sqlite3_column_double(raw, index) })
}

fn column_pointer(handle: usize, column: i32, out: *mut usize, len: *mut usize, name: bool) -> i32 {
	status(|| unsafe {
		output(out, len)?;
		let mut reg: Guard<'_> = registry()?;
		let entry: &mut Statement = stmt(&mut reg, handle)?;
		let present: bool = if name { name_buffer(entry, column)?; true } else { column_buffer(entry, column)? };
		if present { *out = entry.buffer.as_ptr() as usize; *len = entry.buffer.len(); }
		Ok(sql::SQLITE_OK)
	})
}

#[no_mangle]
pub extern "C" fn sn_column_bytes(handle: usize, column: i32, out: *mut usize, len: *mut usize) -> i32 {
	column_pointer(handle, column, out, len, false)
}

#[no_mangle]
pub extern "C" fn sn_column_name(handle: usize, column: i32, out: *mut usize, len: *mut usize) -> i32 {
	column_pointer(handle, column, out, len, true)
}

fn column_copy(handle: usize, column: i32, buffer: *mut u8, capacity: usize, out_len: *mut usize, name: bool) -> i32 {
	status(|| unsafe {
		if out_len.is_null() { return Err(sql::SQLITE_MISUSE); }
		*out_len = 0;
		let mut reg: Guard<'_> = registry()?;
		let entry: &mut Statement = stmt(&mut reg, handle)?;
		if name { name_buffer(entry, column)?; } else { column_buffer(entry, column)?; }
		copy_output(&entry.buffer, buffer, capacity, out_len)
	})
}

#[no_mangle]
pub extern "C" fn sn_column_copy(handle: usize, column: i32, buffer: *mut u8, capacity: usize, out_len: *mut usize) -> i32 {
	column_copy(handle, column, buffer, capacity, out_len, false)
}

#[no_mangle]
pub extern "C" fn sn_column_name_copy(handle: usize, column: i32, buffer: *mut u8, capacity: usize, out_len: *mut usize) -> i32 {
	column_copy(handle, column, buffer, capacity, out_len, true)
}

unsafe fn error_buffer(entry: &mut Database) {
	entry.buffer.extend_from_slice(CStr::from_ptr(sql::sqlite3_errmsg(entry.raw)).to_bytes());
}

#[no_mangle]
pub extern "C" fn sn_error(handle: usize, out: *mut usize, len: *mut usize) -> i32 {
	status(|| unsafe {
		output(out, len)?;
		let mut reg: Guard<'_> = registry()?;
		let entry: &mut Database = db(&mut reg, handle)?;
		error_buffer(entry);
		*out = entry.buffer.as_ptr() as usize;
		*len = entry.buffer.len();
		Ok(sql::SQLITE_OK)
	})
}

#[no_mangle]
pub extern "C" fn sn_error_copy(handle: usize, buffer: *mut u8, capacity: usize, out_len: *mut usize) -> i32 {
	status(|| unsafe {
		if out_len.is_null() { return Err(sql::SQLITE_MISUSE); }
		*out_len = 0;
		let mut reg: Guard<'_> = registry()?;
		let entry: &mut Database = db(&mut reg, handle)?;
		error_buffer(entry);
		copy_output(&entry.buffer, buffer, capacity, out_len)
	})
}

fn database_scalar(handle: usize, action: impl FnOnce(*mut sql::sqlite3) -> i64) -> i64 {
	boundary(0, || {
		let mut reg: Guard<'_> = match registry() { Ok(value) => value, Err(_) => return 0 };
		match db(&mut reg, handle) { Ok(entry) => action(entry.raw), Err(_) => 0 }
	})
}

#[no_mangle]
pub extern "C" fn sn_changes(handle: usize) -> i64 {
	database_scalar(handle, |raw| unsafe { sql::sqlite3_changes64(raw) })
}

#[no_mangle]
pub extern "C" fn sn_last_insert_rowid(handle: usize) -> i64 {
	database_scalar(handle, |raw| unsafe { sql::sqlite3_last_insert_rowid(raw) })
}

#[no_mangle]
pub extern "C" fn sn_busy_timeout(handle: usize, ms: i32) -> i32 {
	status(|| {
		let mut reg: Guard<'_> = registry()?;
		Ok(unsafe { sql::sqlite3_busy_timeout(db(&mut reg, handle)?.raw, ms) })
	})
}

#[no_mangle]
pub extern "C" fn sn_version(out: *mut usize, len: *mut usize) -> i32 {
	status(|| unsafe {
		output(out, len)?;
		let _reg: Guard<'_> = registry()?;
		let value: &CStr = CStr::from_ptr(sql::sqlite3_libversion());
		*out = value.as_ptr() as usize;
		*len = value.to_bytes().len();
		Ok(sql::SQLITE_OK)
	})
}

#[no_mangle]
pub extern "C" fn sn_version_copy(buffer: *mut u8, capacity: usize, out_len: *mut usize) -> i32 {
	status(|| unsafe {
		if out_len.is_null() { return Err(sql::SQLITE_MISUSE); }
		*out_len = 0;
		let _reg: Guard<'_> = registry()?;
		let value: &CStr = CStr::from_ptr(sql::sqlite3_libversion());
		copy_output(value.to_bytes(), buffer, capacity, out_len)
	})
}

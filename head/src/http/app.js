(function(scope){
'use strict';

function F(arity, fun, wrapper) {
  wrapper.a = arity;
  wrapper.f = fun;
  return wrapper;
}

function F2(fun) {
  return F(2, fun, function(a) { return function(b) { return fun(a,b); }; })
}
function F3(fun) {
  return F(3, fun, function(a) {
    return function(b) { return function(c) { return fun(a, b, c); }; };
  });
}
function F4(fun) {
  return F(4, fun, function(a) { return function(b) { return function(c) {
    return function(d) { return fun(a, b, c, d); }; }; };
  });
}
function F5(fun) {
  return F(5, fun, function(a) { return function(b) { return function(c) {
    return function(d) { return function(e) { return fun(a, b, c, d, e); }; }; }; };
  });
}
function F6(fun) {
  return F(6, fun, function(a) { return function(b) { return function(c) {
    return function(d) { return function(e) { return function(f) {
    return fun(a, b, c, d, e, f); }; }; }; }; };
  });
}
function F7(fun) {
  return F(7, fun, function(a) { return function(b) { return function(c) {
    return function(d) { return function(e) { return function(f) {
    return function(g) { return fun(a, b, c, d, e, f, g); }; }; }; }; }; };
  });
}
function F8(fun) {
  return F(8, fun, function(a) { return function(b) { return function(c) {
    return function(d) { return function(e) { return function(f) {
    return function(g) { return function(h) {
    return fun(a, b, c, d, e, f, g, h); }; }; }; }; }; }; };
  });
}
function F9(fun) {
  return F(9, fun, function(a) { return function(b) { return function(c) {
    return function(d) { return function(e) { return function(f) {
    return function(g) { return function(h) { return function(i) {
    return fun(a, b, c, d, e, f, g, h, i); }; }; }; }; }; }; }; };
  });
}

function A2(fun, a, b) {
  return fun.a === 2 ? fun.f(a, b) : fun(a)(b);
}
function A3(fun, a, b, c) {
  return fun.a === 3 ? fun.f(a, b, c) : fun(a)(b)(c);
}
function A4(fun, a, b, c, d) {
  return fun.a === 4 ? fun.f(a, b, c, d) : fun(a)(b)(c)(d);
}
function A5(fun, a, b, c, d, e) {
  return fun.a === 5 ? fun.f(a, b, c, d, e) : fun(a)(b)(c)(d)(e);
}
function A6(fun, a, b, c, d, e, f) {
  return fun.a === 6 ? fun.f(a, b, c, d, e, f) : fun(a)(b)(c)(d)(e)(f);
}
function A7(fun, a, b, c, d, e, f, g) {
  return fun.a === 7 ? fun.f(a, b, c, d, e, f, g) : fun(a)(b)(c)(d)(e)(f)(g);
}
function A8(fun, a, b, c, d, e, f, g, h) {
  return fun.a === 8 ? fun.f(a, b, c, d, e, f, g, h) : fun(a)(b)(c)(d)(e)(f)(g)(h);
}
function A9(fun, a, b, c, d, e, f, g, h, i) {
  return fun.a === 9 ? fun.f(a, b, c, d, e, f, g, h, i) : fun(a)(b)(c)(d)(e)(f)(g)(h)(i);
}




// EQUALITY

function _Utils_eq(x, y)
{
	for (
		var pair, stack = [], isEqual = _Utils_eqHelp(x, y, 0, stack);
		isEqual && (pair = stack.pop());
		isEqual = _Utils_eqHelp(pair.a, pair.b, 0, stack)
		)
	{}

	return isEqual;
}

function _Utils_eqHelp(x, y, depth, stack)
{
	if (x === y)
	{
		return true;
	}

	if (typeof x !== 'object' || x === null || y === null)
	{
		typeof x === 'function' && _Debug_crash(5);
		return false;
	}

	if (depth > 100)
	{
		stack.push(_Utils_Tuple2(x,y));
		return true;
	}

	/**_UNUSED/
	if (x.$ === 'Set_elm_builtin')
	{
		x = $elm$core$Set$toList(x);
		y = $elm$core$Set$toList(y);
	}
	if (x.$ === 'RBNode_elm_builtin' || x.$ === 'RBEmpty_elm_builtin')
	{
		x = $elm$core$Dict$toList(x);
		y = $elm$core$Dict$toList(y);
	}
	//*/

	/**/
	if (x.$ < 0)
	{
		x = $elm$core$Dict$toList(x);
		y = $elm$core$Dict$toList(y);
	}
	//*/

	for (var key in x)
	{
		if (!_Utils_eqHelp(x[key], y[key], depth + 1, stack))
		{
			return false;
		}
	}
	return true;
}

var _Utils_equal = F2(_Utils_eq);
var _Utils_notEqual = F2(function(a, b) { return !_Utils_eq(a,b); });



// COMPARISONS

// Code in Generate/JavaScript.hs, Basics.js, and List.js depends on
// the particular integer values assigned to LT, EQ, and GT.

function _Utils_cmp(x, y, ord)
{
	if (typeof x !== 'object')
	{
		return x === y ? /*EQ*/ 0 : x < y ? /*LT*/ -1 : /*GT*/ 1;
	}

	/**_UNUSED/
	if (x instanceof String)
	{
		var a = x.valueOf();
		var b = y.valueOf();
		return a === b ? 0 : a < b ? -1 : 1;
	}
	//*/

	/**/
	if (typeof x.$ === 'undefined')
	//*/
	/**_UNUSED/
	if (x.$[0] === '#')
	//*/
	{
		return (ord = _Utils_cmp(x.a, y.a))
			? ord
			: (ord = _Utils_cmp(x.b, y.b))
				? ord
				: _Utils_cmp(x.c, y.c);
	}

	// traverse conses until end of a list or a mismatch
	for (; x.b && y.b && !(ord = _Utils_cmp(x.a, y.a)); x = x.b, y = y.b) {} // WHILE_CONSES
	return ord || (x.b ? /*GT*/ 1 : y.b ? /*LT*/ -1 : /*EQ*/ 0);
}

var _Utils_lt = F2(function(a, b) { return _Utils_cmp(a, b) < 0; });
var _Utils_le = F2(function(a, b) { return _Utils_cmp(a, b) < 1; });
var _Utils_gt = F2(function(a, b) { return _Utils_cmp(a, b) > 0; });
var _Utils_ge = F2(function(a, b) { return _Utils_cmp(a, b) >= 0; });

var _Utils_compare = F2(function(x, y)
{
	var n = _Utils_cmp(x, y);
	return n < 0 ? $elm$core$Basics$LT : n ? $elm$core$Basics$GT : $elm$core$Basics$EQ;
});


// COMMON VALUES

var _Utils_Tuple0 = 0;
var _Utils_Tuple0_UNUSED = { $: '#0' };

function _Utils_Tuple2(a, b) { return { a: a, b: b }; }
function _Utils_Tuple2_UNUSED(a, b) { return { $: '#2', a: a, b: b }; }

function _Utils_Tuple3(a, b, c) { return { a: a, b: b, c: c }; }
function _Utils_Tuple3_UNUSED(a, b, c) { return { $: '#3', a: a, b: b, c: c }; }

function _Utils_chr(c) { return c; }
function _Utils_chr_UNUSED(c) { return new String(c); }


// RECORDS

function _Utils_update(oldRecord, updatedFields)
{
	var newRecord = {};

	for (var key in oldRecord)
	{
		newRecord[key] = oldRecord[key];
	}

	for (var key in updatedFields)
	{
		newRecord[key] = updatedFields[key];
	}

	return newRecord;
}


// APPEND

var _Utils_append = F2(_Utils_ap);

function _Utils_ap(xs, ys)
{
	// append Strings
	if (typeof xs === 'string')
	{
		return xs + ys;
	}

	// append Lists
	if (!xs.b)
	{
		return ys;
	}
	var root = _List_Cons(xs.a, ys);
	xs = xs.b
	for (var curr = root; xs.b; xs = xs.b) // WHILE_CONS
	{
		curr = curr.b = _List_Cons(xs.a, ys);
	}
	return root;
}



var _List_Nil = { $: 0 };
var _List_Nil_UNUSED = { $: '[]' };

function _List_Cons(hd, tl) { return { $: 1, a: hd, b: tl }; }
function _List_Cons_UNUSED(hd, tl) { return { $: '::', a: hd, b: tl }; }


var _List_cons = F2(_List_Cons);

function _List_fromArray(arr)
{
	var out = _List_Nil;
	for (var i = arr.length; i--; )
	{
		out = _List_Cons(arr[i], out);
	}
	return out;
}

function _List_toArray(xs)
{
	for (var out = []; xs.b; xs = xs.b) // WHILE_CONS
	{
		out.push(xs.a);
	}
	return out;
}

var _List_map2 = F3(function(f, xs, ys)
{
	for (var arr = []; xs.b && ys.b; xs = xs.b, ys = ys.b) // WHILE_CONSES
	{
		arr.push(A2(f, xs.a, ys.a));
	}
	return _List_fromArray(arr);
});

var _List_map3 = F4(function(f, xs, ys, zs)
{
	for (var arr = []; xs.b && ys.b && zs.b; xs = xs.b, ys = ys.b, zs = zs.b) // WHILE_CONSES
	{
		arr.push(A3(f, xs.a, ys.a, zs.a));
	}
	return _List_fromArray(arr);
});

var _List_map4 = F5(function(f, ws, xs, ys, zs)
{
	for (var arr = []; ws.b && xs.b && ys.b && zs.b; ws = ws.b, xs = xs.b, ys = ys.b, zs = zs.b) // WHILE_CONSES
	{
		arr.push(A4(f, ws.a, xs.a, ys.a, zs.a));
	}
	return _List_fromArray(arr);
});

var _List_map5 = F6(function(f, vs, ws, xs, ys, zs)
{
	for (var arr = []; vs.b && ws.b && xs.b && ys.b && zs.b; vs = vs.b, ws = ws.b, xs = xs.b, ys = ys.b, zs = zs.b) // WHILE_CONSES
	{
		arr.push(A5(f, vs.a, ws.a, xs.a, ys.a, zs.a));
	}
	return _List_fromArray(arr);
});

var _List_sortBy = F2(function(f, xs)
{
	return _List_fromArray(_List_toArray(xs).sort(function(a, b) {
		return _Utils_cmp(f(a), f(b));
	}));
});

var _List_sortWith = F2(function(f, xs)
{
	return _List_fromArray(_List_toArray(xs).sort(function(a, b) {
		var ord = A2(f, a, b);
		return ord === $elm$core$Basics$EQ ? 0 : ord === $elm$core$Basics$LT ? -1 : 1;
	}));
});



var _JsArray_empty = [];

function _JsArray_singleton(value)
{
    return [value];
}

function _JsArray_length(array)
{
    return array.length;
}

var _JsArray_initialize = F3(function(size, offset, func)
{
    var result = new Array(size);

    for (var i = 0; i < size; i++)
    {
        result[i] = func(offset + i);
    }

    return result;
});

var _JsArray_initializeFromList = F2(function (max, ls)
{
    var result = new Array(max);

    for (var i = 0; i < max && ls.b; i++)
    {
        result[i] = ls.a;
        ls = ls.b;
    }

    result.length = i;
    return _Utils_Tuple2(result, ls);
});

var _JsArray_unsafeGet = F2(function(index, array)
{
    return array[index];
});

var _JsArray_unsafeSet = F3(function(index, value, array)
{
    var length = array.length;
    var result = new Array(length);

    for (var i = 0; i < length; i++)
    {
        result[i] = array[i];
    }

    result[index] = value;
    return result;
});

var _JsArray_push = F2(function(value, array)
{
    var length = array.length;
    var result = new Array(length + 1);

    for (var i = 0; i < length; i++)
    {
        result[i] = array[i];
    }

    result[length] = value;
    return result;
});

var _JsArray_foldl = F3(function(func, acc, array)
{
    var length = array.length;

    for (var i = 0; i < length; i++)
    {
        acc = A2(func, array[i], acc);
    }

    return acc;
});

var _JsArray_foldr = F3(function(func, acc, array)
{
    for (var i = array.length - 1; i >= 0; i--)
    {
        acc = A2(func, array[i], acc);
    }

    return acc;
});

var _JsArray_map = F2(function(func, array)
{
    var length = array.length;
    var result = new Array(length);

    for (var i = 0; i < length; i++)
    {
        result[i] = func(array[i]);
    }

    return result;
});

var _JsArray_indexedMap = F3(function(func, offset, array)
{
    var length = array.length;
    var result = new Array(length);

    for (var i = 0; i < length; i++)
    {
        result[i] = A2(func, offset + i, array[i]);
    }

    return result;
});

var _JsArray_slice = F3(function(from, to, array)
{
    return array.slice(from, to);
});

var _JsArray_appendN = F3(function(n, dest, source)
{
    var destLen = dest.length;
    var itemsToCopy = n - destLen;

    if (itemsToCopy > source.length)
    {
        itemsToCopy = source.length;
    }

    var size = destLen + itemsToCopy;
    var result = new Array(size);

    for (var i = 0; i < destLen; i++)
    {
        result[i] = dest[i];
    }

    for (var i = 0; i < itemsToCopy; i++)
    {
        result[i + destLen] = source[i];
    }

    return result;
});



// LOG

var _Debug_log = F2(function(tag, value)
{
	return value;
});

var _Debug_log_UNUSED = F2(function(tag, value)
{
	console.log(tag + ': ' + _Debug_toString(value));
	return value;
});


// TODOS

function _Debug_todo(moduleName, region)
{
	return function(message) {
		_Debug_crash(8, moduleName, region, message);
	};
}

function _Debug_todoCase(moduleName, region, value)
{
	return function(message) {
		_Debug_crash(9, moduleName, region, value, message);
	};
}


// TO STRING

function _Debug_toString(value)
{
	return '<internals>';
}

function _Debug_toString_UNUSED(value)
{
	return _Debug_toAnsiString(false, value);
}

function _Debug_toAnsiString(ansi, value)
{
	if (typeof value === 'function')
	{
		return _Debug_internalColor(ansi, '<function>');
	}

	if (typeof value === 'boolean')
	{
		return _Debug_ctorColor(ansi, value ? 'True' : 'False');
	}

	if (typeof value === 'number')
	{
		return _Debug_numberColor(ansi, value + '');
	}

	if (value instanceof String)
	{
		return _Debug_charColor(ansi, "'" + _Debug_addSlashes(value, true) + "'");
	}

	if (typeof value === 'string')
	{
		return _Debug_stringColor(ansi, '"' + _Debug_addSlashes(value, false) + '"');
	}

	if (typeof value === 'object' && '$' in value)
	{
		var tag = value.$;

		if (typeof tag === 'number')
		{
			return _Debug_internalColor(ansi, '<internals>');
		}

		if (tag[0] === '#')
		{
			var output = [];
			for (var k in value)
			{
				if (k === '$') continue;
				output.push(_Debug_toAnsiString(ansi, value[k]));
			}
			return '(' + output.join(',') + ')';
		}

		if (tag === 'Set_elm_builtin')
		{
			return _Debug_ctorColor(ansi, 'Set')
				+ _Debug_fadeColor(ansi, '.fromList') + ' '
				+ _Debug_toAnsiString(ansi, $elm$core$Set$toList(value));
		}

		if (tag === 'RBNode_elm_builtin' || tag === 'RBEmpty_elm_builtin')
		{
			return _Debug_ctorColor(ansi, 'Dict')
				+ _Debug_fadeColor(ansi, '.fromList') + ' '
				+ _Debug_toAnsiString(ansi, $elm$core$Dict$toList(value));
		}

		if (tag === 'Array_elm_builtin')
		{
			return _Debug_ctorColor(ansi, 'Array')
				+ _Debug_fadeColor(ansi, '.fromList') + ' '
				+ _Debug_toAnsiString(ansi, $elm$core$Array$toList(value));
		}

		if (tag === '::' || tag === '[]')
		{
			var output = '[';

			value.b && (output += _Debug_toAnsiString(ansi, value.a), value = value.b)

			for (; value.b; value = value.b) // WHILE_CONS
			{
				output += ',' + _Debug_toAnsiString(ansi, value.a);
			}
			return output + ']';
		}

		var output = '';
		for (var i in value)
		{
			if (i === '$') continue;
			var str = _Debug_toAnsiString(ansi, value[i]);
			var c0 = str[0];
			var parenless = c0 === '{' || c0 === '(' || c0 === '[' || c0 === '<' || c0 === '"' || str.indexOf(' ') < 0;
			output += ' ' + (parenless ? str : '(' + str + ')');
		}
		return _Debug_ctorColor(ansi, tag) + output;
	}

	if (typeof DataView === 'function' && value instanceof DataView)
	{
		return _Debug_stringColor(ansi, '<' + value.byteLength + ' bytes>');
	}

	if (typeof File !== 'undefined' && value instanceof File)
	{
		return _Debug_internalColor(ansi, '<' + value.name + '>');
	}

	if (typeof value === 'object')
	{
		var output = [];
		for (var key in value)
		{
			var field = key[0] === '_' ? key.slice(1) : key;
			output.push(_Debug_fadeColor(ansi, field) + ' = ' + _Debug_toAnsiString(ansi, value[key]));
		}
		if (output.length === 0)
		{
			return '{}';
		}
		return '{ ' + output.join(', ') + ' }';
	}

	return _Debug_internalColor(ansi, '<internals>');
}

function _Debug_addSlashes(str, isChar)
{
	var s = str
		.replace(/\\/g, '\\\\')
		.replace(/\n/g, '\\n')
		.replace(/\t/g, '\\t')
		.replace(/\r/g, '\\r')
		.replace(/\v/g, '\\v')
		.replace(/\0/g, '\\0');

	if (isChar)
	{
		return s.replace(/\'/g, '\\\'');
	}
	else
	{
		return s.replace(/\"/g, '\\"');
	}
}

function _Debug_ctorColor(ansi, string)
{
	return ansi ? '\x1b[96m' + string + '\x1b[0m' : string;
}

function _Debug_numberColor(ansi, string)
{
	return ansi ? '\x1b[95m' + string + '\x1b[0m' : string;
}

function _Debug_stringColor(ansi, string)
{
	return ansi ? '\x1b[93m' + string + '\x1b[0m' : string;
}

function _Debug_charColor(ansi, string)
{
	return ansi ? '\x1b[92m' + string + '\x1b[0m' : string;
}

function _Debug_fadeColor(ansi, string)
{
	return ansi ? '\x1b[37m' + string + '\x1b[0m' : string;
}

function _Debug_internalColor(ansi, string)
{
	return ansi ? '\x1b[36m' + string + '\x1b[0m' : string;
}

function _Debug_toHexDigit(n)
{
	return String.fromCharCode(n < 10 ? 48 + n : 55 + n);
}


// CRASH


function _Debug_crash(identifier)
{
	throw new Error('https://github.com/elm/core/blob/1.0.0/hints/' + identifier + '.md');
}


function _Debug_crash_UNUSED(identifier, fact1, fact2, fact3, fact4)
{
	switch(identifier)
	{
		case 0:
			throw new Error('What node should I take over? In JavaScript I need something like:\n\n    Elm.Main.init({\n        node: document.getElementById("elm-node")\n    })\n\nYou need to do this with any Browser.sandbox or Browser.element program.');

		case 1:
			throw new Error('Browser.application programs cannot handle URLs like this:\n\n    ' + document.location.href + '\n\nWhat is the root? The root of your file system? Try looking at this program with `elm reactor` or some other server.');

		case 2:
			var jsonErrorString = fact1;
			throw new Error('Problem with the flags given to your Elm program on initialization.\n\n' + jsonErrorString);

		case 3:
			var portName = fact1;
			throw new Error('There can only be one port named `' + portName + '`, but your program has multiple.');

		case 4:
			var portName = fact1;
			var problem = fact2;
			throw new Error('Trying to send an unexpected type of value through port `' + portName + '`:\n' + problem);

		case 5:
			throw new Error('Trying to use `(==)` on functions.\nThere is no way to know if functions are "the same" in the Elm sense.\nRead more about this at https://package.elm-lang.org/packages/elm/core/latest/Basics#== which describes why it is this way and what the better version will look like.');

		case 6:
			var moduleName = fact1;
			throw new Error('Your page is loading multiple Elm scripts with a module named ' + moduleName + '. Maybe a duplicate script is getting loaded accidentally? If not, rename one of them so I know which is which!');

		case 8:
			var moduleName = fact1;
			var region = fact2;
			var message = fact3;
			throw new Error('TODO in module `' + moduleName + '` ' + _Debug_regionToString(region) + '\n\n' + message);

		case 9:
			var moduleName = fact1;
			var region = fact2;
			var value = fact3;
			var message = fact4;
			throw new Error(
				'TODO in module `' + moduleName + '` from the `case` expression '
				+ _Debug_regionToString(region) + '\n\nIt received the following value:\n\n    '
				+ _Debug_toString(value).replace('\n', '\n    ')
				+ '\n\nBut the branch that handles it says:\n\n    ' + message.replace('\n', '\n    ')
			);

		case 10:
			throw new Error('Bug in https://github.com/elm/virtual-dom/issues');

		case 11:
			throw new Error('Cannot perform mod 0. Division by zero error.');
	}
}

function _Debug_regionToString(region)
{
	if (region.ch.bv === region.cM.bv)
	{
		return 'on line ' + region.ch.bv;
	}
	return 'on lines ' + region.ch.bv + ' through ' + region.cM.bv;
}



// MATH

var _Basics_add = F2(function(a, b) { return a + b; });
var _Basics_sub = F2(function(a, b) { return a - b; });
var _Basics_mul = F2(function(a, b) { return a * b; });
var _Basics_fdiv = F2(function(a, b) { return a / b; });
var _Basics_idiv = F2(function(a, b) { return (a / b) | 0; });
var _Basics_pow = F2(Math.pow);

var _Basics_remainderBy = F2(function(b, a) { return a % b; });

// https://www.microsoft.com/en-us/research/wp-content/uploads/2016/02/divmodnote-letter.pdf
var _Basics_modBy = F2(function(modulus, x)
{
	var answer = x % modulus;
	return modulus === 0
		? _Debug_crash(11)
		:
	((answer > 0 && modulus < 0) || (answer < 0 && modulus > 0))
		? answer + modulus
		: answer;
});


// TRIGONOMETRY

var _Basics_pi = Math.PI;
var _Basics_e = Math.E;
var _Basics_cos = Math.cos;
var _Basics_sin = Math.sin;
var _Basics_tan = Math.tan;
var _Basics_acos = Math.acos;
var _Basics_asin = Math.asin;
var _Basics_atan = Math.atan;
var _Basics_atan2 = F2(Math.atan2);


// MORE MATH

function _Basics_toFloat(x) { return x; }
function _Basics_truncate(n) { return n | 0; }
function _Basics_isInfinite(n) { return n === Infinity || n === -Infinity; }

var _Basics_ceiling = Math.ceil;
var _Basics_floor = Math.floor;
var _Basics_round = Math.round;
var _Basics_sqrt = Math.sqrt;
var _Basics_log = Math.log;
var _Basics_isNaN = isNaN;


// BOOLEANS

function _Basics_not(bool) { return !bool; }
var _Basics_and = F2(function(a, b) { return a && b; });
var _Basics_or  = F2(function(a, b) { return a || b; });
var _Basics_xor = F2(function(a, b) { return a !== b; });



var _String_cons = F2(function(chr, str)
{
	return chr + str;
});

function _String_uncons(string)
{
	var word = string.charCodeAt(0);
	return !isNaN(word)
		? $elm$core$Maybe$Just(
			0xD800 <= word && word <= 0xDBFF
				? _Utils_Tuple2(_Utils_chr(string[0] + string[1]), string.slice(2))
				: _Utils_Tuple2(_Utils_chr(string[0]), string.slice(1))
		)
		: $elm$core$Maybe$Nothing;
}

var _String_append = F2(function(a, b)
{
	return a + b;
});

function _String_length(str)
{
	return str.length;
}

var _String_map = F2(function(func, string)
{
	var len = string.length;
	var array = new Array(len);
	var i = 0;
	while (i < len)
	{
		var word = string.charCodeAt(i);
		if (0xD800 <= word && word <= 0xDBFF)
		{
			array[i] = func(_Utils_chr(string[i] + string[i+1]));
			i += 2;
			continue;
		}
		array[i] = func(_Utils_chr(string[i]));
		i++;
	}
	return array.join('');
});

var _String_filter = F2(function(isGood, str)
{
	var arr = [];
	var len = str.length;
	var i = 0;
	while (i < len)
	{
		var char = str[i];
		var word = str.charCodeAt(i);
		i++;
		if (0xD800 <= word && word <= 0xDBFF)
		{
			char += str[i];
			i++;
		}

		if (isGood(_Utils_chr(char)))
		{
			arr.push(char);
		}
	}
	return arr.join('');
});

function _String_reverse(str)
{
	var len = str.length;
	var arr = new Array(len);
	var i = 0;
	while (i < len)
	{
		var word = str.charCodeAt(i);
		if (0xD800 <= word && word <= 0xDBFF)
		{
			arr[len - i] = str[i + 1];
			i++;
			arr[len - i] = str[i - 1];
			i++;
		}
		else
		{
			arr[len - i] = str[i];
			i++;
		}
	}
	return arr.join('');
}

var _String_foldl = F3(function(func, state, string)
{
	var len = string.length;
	var i = 0;
	while (i < len)
	{
		var char = string[i];
		var word = string.charCodeAt(i);
		i++;
		if (0xD800 <= word && word <= 0xDBFF)
		{
			char += string[i];
			i++;
		}
		state = A2(func, _Utils_chr(char), state);
	}
	return state;
});

var _String_foldr = F3(function(func, state, string)
{
	var i = string.length;
	while (i--)
	{
		var char = string[i];
		var word = string.charCodeAt(i);
		if (0xDC00 <= word && word <= 0xDFFF)
		{
			i--;
			char = string[i] + char;
		}
		state = A2(func, _Utils_chr(char), state);
	}
	return state;
});

var _String_split = F2(function(sep, str)
{
	return str.split(sep);
});

var _String_join = F2(function(sep, strs)
{
	return strs.join(sep);
});

var _String_slice = F3(function(start, end, str) {
	return str.slice(start, end);
});

function _String_trim(str)
{
	return str.trim();
}

function _String_trimLeft(str)
{
	return str.replace(/^\s+/, '');
}

function _String_trimRight(str)
{
	return str.replace(/\s+$/, '');
}

function _String_words(str)
{
	return _List_fromArray(str.trim().split(/\s+/g));
}

function _String_lines(str)
{
	return _List_fromArray(str.split(/\r\n|\r|\n/g));
}

function _String_toUpper(str)
{
	return str.toUpperCase();
}

function _String_toLower(str)
{
	return str.toLowerCase();
}

var _String_any = F2(function(isGood, string)
{
	var i = string.length;
	while (i--)
	{
		var char = string[i];
		var word = string.charCodeAt(i);
		if (0xDC00 <= word && word <= 0xDFFF)
		{
			i--;
			char = string[i] + char;
		}
		if (isGood(_Utils_chr(char)))
		{
			return true;
		}
	}
	return false;
});

var _String_all = F2(function(isGood, string)
{
	var i = string.length;
	while (i--)
	{
		var char = string[i];
		var word = string.charCodeAt(i);
		if (0xDC00 <= word && word <= 0xDFFF)
		{
			i--;
			char = string[i] + char;
		}
		if (!isGood(_Utils_chr(char)))
		{
			return false;
		}
	}
	return true;
});

var _String_contains = F2(function(sub, str)
{
	return str.indexOf(sub) > -1;
});

var _String_startsWith = F2(function(sub, str)
{
	return str.indexOf(sub) === 0;
});

var _String_endsWith = F2(function(sub, str)
{
	return str.length >= sub.length &&
		str.lastIndexOf(sub) === str.length - sub.length;
});

var _String_indexes = F2(function(sub, str)
{
	var subLen = sub.length;

	if (subLen < 1)
	{
		return _List_Nil;
	}

	var i = 0;
	var is = [];

	while ((i = str.indexOf(sub, i)) > -1)
	{
		is.push(i);
		i = i + subLen;
	}

	return _List_fromArray(is);
});


// TO STRING

function _String_fromNumber(number)
{
	return number + '';
}


// INT CONVERSIONS

function _String_toInt(str)
{
	var total = 0;
	var code0 = str.charCodeAt(0);
	var start = code0 == 0x2B /* + */ || code0 == 0x2D /* - */ ? 1 : 0;

	for (var i = start; i < str.length; ++i)
	{
		var code = str.charCodeAt(i);
		if (code < 0x30 || 0x39 < code)
		{
			return $elm$core$Maybe$Nothing;
		}
		total = 10 * total + code - 0x30;
	}

	return i == start
		? $elm$core$Maybe$Nothing
		: $elm$core$Maybe$Just(code0 == 0x2D ? -total : total);
}


// FLOAT CONVERSIONS

function _String_toFloat(s)
{
	// check if it is a hex, octal, or binary number
	if (s.length === 0 || /[\sxbo]/.test(s))
	{
		return $elm$core$Maybe$Nothing;
	}
	var n = +s;
	// faster isNaN check
	return n === n ? $elm$core$Maybe$Just(n) : $elm$core$Maybe$Nothing;
}

function _String_fromList(chars)
{
	return _List_toArray(chars).join('');
}




function _Char_toCode(char)
{
	var code = char.charCodeAt(0);
	if (0xD800 <= code && code <= 0xDBFF)
	{
		return (code - 0xD800) * 0x400 + char.charCodeAt(1) - 0xDC00 + 0x10000
	}
	return code;
}

function _Char_fromCode(code)
{
	return _Utils_chr(
		(code < 0 || 0x10FFFF < code)
			? '\uFFFD'
			:
		(code <= 0xFFFF)
			? String.fromCharCode(code)
			:
		(code -= 0x10000,
			String.fromCharCode(Math.floor(code / 0x400) + 0xD800, code % 0x400 + 0xDC00)
		)
	);
}

function _Char_toUpper(char)
{
	return _Utils_chr(char.toUpperCase());
}

function _Char_toLower(char)
{
	return _Utils_chr(char.toLowerCase());
}

function _Char_toLocaleUpper(char)
{
	return _Utils_chr(char.toLocaleUpperCase());
}

function _Char_toLocaleLower(char)
{
	return _Utils_chr(char.toLocaleLowerCase());
}



/**_UNUSED/
function _Json_errorToString(error)
{
	return $elm$json$Json$Decode$errorToString(error);
}
//*/


// CORE DECODERS

function _Json_succeed(msg)
{
	return {
		$: 0,
		a: msg
	};
}

function _Json_fail(msg)
{
	return {
		$: 1,
		a: msg
	};
}

function _Json_decodePrim(decoder)
{
	return { $: 2, b: decoder };
}

var _Json_decodeInt = _Json_decodePrim(function(value) {
	return (typeof value !== 'number')
		? _Json_expecting('an INT', value)
		:
	(-2147483647 < value && value < 2147483647 && (value | 0) === value)
		? $elm$core$Result$Ok(value)
		:
	(isFinite(value) && !(value % 1))
		? $elm$core$Result$Ok(value)
		: _Json_expecting('an INT', value);
});

var _Json_decodeBool = _Json_decodePrim(function(value) {
	return (typeof value === 'boolean')
		? $elm$core$Result$Ok(value)
		: _Json_expecting('a BOOL', value);
});

var _Json_decodeFloat = _Json_decodePrim(function(value) {
	return (typeof value === 'number')
		? $elm$core$Result$Ok(value)
		: _Json_expecting('a FLOAT', value);
});

var _Json_decodeValue = _Json_decodePrim(function(value) {
	return $elm$core$Result$Ok(_Json_wrap(value));
});

var _Json_decodeString = _Json_decodePrim(function(value) {
	return (typeof value === 'string')
		? $elm$core$Result$Ok(value)
		: (value instanceof String)
			? $elm$core$Result$Ok(value + '')
			: _Json_expecting('a STRING', value);
});

function _Json_decodeList(decoder) { return { $: 3, b: decoder }; }
function _Json_decodeArray(decoder) { return { $: 4, b: decoder }; }

function _Json_decodeNull(value) { return { $: 5, c: value }; }

var _Json_decodeField = F2(function(field, decoder)
{
	return {
		$: 6,
		d: field,
		b: decoder
	};
});

var _Json_decodeIndex = F2(function(index, decoder)
{
	return {
		$: 7,
		e: index,
		b: decoder
	};
});

function _Json_decodeKeyValuePairs(decoder)
{
	return {
		$: 8,
		b: decoder
	};
}

function _Json_mapMany(f, decoders)
{
	return {
		$: 9,
		f: f,
		g: decoders
	};
}

var _Json_andThen = F2(function(callback, decoder)
{
	return {
		$: 10,
		b: decoder,
		h: callback
	};
});

function _Json_oneOf(decoders)
{
	return {
		$: 11,
		g: decoders
	};
}


// DECODING OBJECTS

var _Json_map1 = F2(function(f, d1)
{
	return _Json_mapMany(f, [d1]);
});

var _Json_map2 = F3(function(f, d1, d2)
{
	return _Json_mapMany(f, [d1, d2]);
});

var _Json_map3 = F4(function(f, d1, d2, d3)
{
	return _Json_mapMany(f, [d1, d2, d3]);
});

var _Json_map4 = F5(function(f, d1, d2, d3, d4)
{
	return _Json_mapMany(f, [d1, d2, d3, d4]);
});

var _Json_map5 = F6(function(f, d1, d2, d3, d4, d5)
{
	return _Json_mapMany(f, [d1, d2, d3, d4, d5]);
});

var _Json_map6 = F7(function(f, d1, d2, d3, d4, d5, d6)
{
	return _Json_mapMany(f, [d1, d2, d3, d4, d5, d6]);
});

var _Json_map7 = F8(function(f, d1, d2, d3, d4, d5, d6, d7)
{
	return _Json_mapMany(f, [d1, d2, d3, d4, d5, d6, d7]);
});

var _Json_map8 = F9(function(f, d1, d2, d3, d4, d5, d6, d7, d8)
{
	return _Json_mapMany(f, [d1, d2, d3, d4, d5, d6, d7, d8]);
});


// DECODE

var _Json_runOnString = F2(function(decoder, string)
{
	try
	{
		var value = JSON.parse(string);
		return _Json_runHelp(decoder, value);
	}
	catch (e)
	{
		return $elm$core$Result$Err(A2($elm$json$Json$Decode$Failure, 'This is not valid JSON! ' + e.message, _Json_wrap(string)));
	}
});

var _Json_run = F2(function(decoder, value)
{
	return _Json_runHelp(decoder, _Json_unwrap(value));
});

function _Json_runHelp(decoder, value)
{
	switch (decoder.$)
	{
		case 2:
			return decoder.b(value);

		case 5:
			return (value === null)
				? $elm$core$Result$Ok(decoder.c)
				: _Json_expecting('null', value);

		case 3:
			if (!_Json_isArray(value))
			{
				return _Json_expecting('a LIST', value);
			}
			return _Json_runArrayDecoder(decoder.b, value, _List_fromArray);

		case 4:
			if (!_Json_isArray(value))
			{
				return _Json_expecting('an ARRAY', value);
			}
			return _Json_runArrayDecoder(decoder.b, value, _Json_toElmArray);

		case 6:
			var field = decoder.d;
			if (typeof value !== 'object' || value === null || !(field in value))
			{
				return _Json_expecting('an OBJECT with a field named `' + field + '`', value);
			}
			var result = _Json_runHelp(decoder.b, value[field]);
			return ($elm$core$Result$isOk(result)) ? result : $elm$core$Result$Err(A2($elm$json$Json$Decode$Field, field, result.a));

		case 7:
			var index = decoder.e;
			if (!_Json_isArray(value))
			{
				return _Json_expecting('an ARRAY', value);
			}
			if (index >= value.length)
			{
				return _Json_expecting('a LONGER array. Need index ' + index + ' but only see ' + value.length + ' entries', value);
			}
			var result = _Json_runHelp(decoder.b, value[index]);
			return ($elm$core$Result$isOk(result)) ? result : $elm$core$Result$Err(A2($elm$json$Json$Decode$Index, index, result.a));

		case 8:
			if (typeof value !== 'object' || value === null || _Json_isArray(value))
			{
				return _Json_expecting('an OBJECT', value);
			}

			var keyValuePairs = _List_Nil;
			// TODO test perf of Object.keys and switch when support is good enough
			for (var key in value)
			{
				if (value.hasOwnProperty(key))
				{
					var result = _Json_runHelp(decoder.b, value[key]);
					if (!$elm$core$Result$isOk(result))
					{
						return $elm$core$Result$Err(A2($elm$json$Json$Decode$Field, key, result.a));
					}
					keyValuePairs = _List_Cons(_Utils_Tuple2(key, result.a), keyValuePairs);
				}
			}
			return $elm$core$Result$Ok($elm$core$List$reverse(keyValuePairs));

		case 9:
			var answer = decoder.f;
			var decoders = decoder.g;
			for (var i = 0; i < decoders.length; i++)
			{
				var result = _Json_runHelp(decoders[i], value);
				if (!$elm$core$Result$isOk(result))
				{
					return result;
				}
				answer = answer(result.a);
			}
			return $elm$core$Result$Ok(answer);

		case 10:
			var result = _Json_runHelp(decoder.b, value);
			return (!$elm$core$Result$isOk(result))
				? result
				: _Json_runHelp(decoder.h(result.a), value);

		case 11:
			var errors = _List_Nil;
			for (var temp = decoder.g; temp.b; temp = temp.b) // WHILE_CONS
			{
				var result = _Json_runHelp(temp.a, value);
				if ($elm$core$Result$isOk(result))
				{
					return result;
				}
				errors = _List_Cons(result.a, errors);
			}
			return $elm$core$Result$Err($elm$json$Json$Decode$OneOf($elm$core$List$reverse(errors)));

		case 1:
			return $elm$core$Result$Err(A2($elm$json$Json$Decode$Failure, decoder.a, _Json_wrap(value)));

		case 0:
			return $elm$core$Result$Ok(decoder.a);
	}
}

function _Json_runArrayDecoder(decoder, value, toElmValue)
{
	var len = value.length;
	var array = new Array(len);
	for (var i = 0; i < len; i++)
	{
		var result = _Json_runHelp(decoder, value[i]);
		if (!$elm$core$Result$isOk(result))
		{
			return $elm$core$Result$Err(A2($elm$json$Json$Decode$Index, i, result.a));
		}
		array[i] = result.a;
	}
	return $elm$core$Result$Ok(toElmValue(array));
}

function _Json_isArray(value)
{
	return Array.isArray(value) || (typeof FileList !== 'undefined' && value instanceof FileList);
}

function _Json_toElmArray(array)
{
	return A2($elm$core$Array$initialize, array.length, function(i) { return array[i]; });
}

function _Json_expecting(type, value)
{
	return $elm$core$Result$Err(A2($elm$json$Json$Decode$Failure, 'Expecting ' + type, _Json_wrap(value)));
}


// EQUALITY

function _Json_equality(x, y)
{
	if (x === y)
	{
		return true;
	}

	if (x.$ !== y.$)
	{
		return false;
	}

	switch (x.$)
	{
		case 0:
		case 1:
			return x.a === y.a;

		case 2:
			return x.b === y.b;

		case 5:
			return x.c === y.c;

		case 3:
		case 4:
		case 8:
			return _Json_equality(x.b, y.b);

		case 6:
			return x.d === y.d && _Json_equality(x.b, y.b);

		case 7:
			return x.e === y.e && _Json_equality(x.b, y.b);

		case 9:
			return x.f === y.f && _Json_listEquality(x.g, y.g);

		case 10:
			return x.h === y.h && _Json_equality(x.b, y.b);

		case 11:
			return _Json_listEquality(x.g, y.g);
	}
}

function _Json_listEquality(aDecoders, bDecoders)
{
	var len = aDecoders.length;
	if (len !== bDecoders.length)
	{
		return false;
	}
	for (var i = 0; i < len; i++)
	{
		if (!_Json_equality(aDecoders[i], bDecoders[i]))
		{
			return false;
		}
	}
	return true;
}


// ENCODE

var _Json_encode = F2(function(indentLevel, value)
{
	return JSON.stringify(_Json_unwrap(value), null, indentLevel) + '';
});

function _Json_wrap_UNUSED(value) { return { $: 0, a: value }; }
function _Json_unwrap_UNUSED(value) { return value.a; }

function _Json_wrap(value) { return value; }
function _Json_unwrap(value) { return value; }

function _Json_emptyArray() { return []; }
function _Json_emptyObject() { return {}; }

var _Json_addField = F3(function(key, value, object)
{
	object[key] = _Json_unwrap(value);
	return object;
});

function _Json_addEntry(func)
{
	return F2(function(entry, array)
	{
		array.push(_Json_unwrap(func(entry)));
		return array;
	});
}

var _Json_encodeNull = _Json_wrap(null);



// TASKS

function _Scheduler_succeed(value)
{
	return {
		$: 0,
		a: value
	};
}

function _Scheduler_fail(error)
{
	return {
		$: 1,
		a: error
	};
}

function _Scheduler_binding(callback)
{
	return {
		$: 2,
		b: callback,
		c: null
	};
}

var _Scheduler_andThen = F2(function(callback, task)
{
	return {
		$: 3,
		b: callback,
		d: task
	};
});

var _Scheduler_onError = F2(function(callback, task)
{
	return {
		$: 4,
		b: callback,
		d: task
	};
});

function _Scheduler_receive(callback)
{
	return {
		$: 5,
		b: callback
	};
}


// PROCESSES

var _Scheduler_guid = 0;

function _Scheduler_rawSpawn(task)
{
	var proc = {
		$: 0,
		e: _Scheduler_guid++,
		f: task,
		g: null,
		h: []
	};

	_Scheduler_enqueue(proc);

	return proc;
}

function _Scheduler_spawn(task)
{
	return _Scheduler_binding(function(callback) {
		callback(_Scheduler_succeed(_Scheduler_rawSpawn(task)));
	});
}

function _Scheduler_rawSend(proc, msg)
{
	proc.h.push(msg);
	_Scheduler_enqueue(proc);
}

var _Scheduler_send = F2(function(proc, msg)
{
	return _Scheduler_binding(function(callback) {
		_Scheduler_rawSend(proc, msg);
		callback(_Scheduler_succeed(_Utils_Tuple0));
	});
});

function _Scheduler_kill(proc)
{
	return _Scheduler_binding(function(callback) {
		var task = proc.f;
		if (task.$ === 2 && task.c)
		{
			task.c();
		}

		proc.f = null;

		callback(_Scheduler_succeed(_Utils_Tuple0));
	});
}


/* STEP PROCESSES

type alias Process =
  { $ : tag
  , id : unique_id
  , root : Task
  , stack : null | { $: SUCCEED | FAIL, a: callback, b: stack }
  , mailbox : [msg]
  }

*/


var _Scheduler_working = false;
var _Scheduler_queue = [];


function _Scheduler_enqueue(proc)
{
	_Scheduler_queue.push(proc);
	if (_Scheduler_working)
	{
		return;
	}
	_Scheduler_working = true;
	while (proc = _Scheduler_queue.shift())
	{
		_Scheduler_step(proc);
	}
	_Scheduler_working = false;
}


function _Scheduler_step(proc)
{
	while (proc.f)
	{
		var rootTag = proc.f.$;
		if (rootTag === 0 || rootTag === 1)
		{
			while (proc.g && proc.g.$ !== rootTag)
			{
				proc.g = proc.g.i;
			}
			if (!proc.g)
			{
				return;
			}
			proc.f = proc.g.b(proc.f.a);
			proc.g = proc.g.i;
		}
		else if (rootTag === 2)
		{
			proc.f.c = proc.f.b(function(newRoot) {
				proc.f = newRoot;
				_Scheduler_enqueue(proc);
			});
			return;
		}
		else if (rootTag === 5)
		{
			if (proc.h.length === 0)
			{
				return;
			}
			proc.f = proc.f.b(proc.h.shift());
		}
		else // if (rootTag === 3 || rootTag === 4)
		{
			proc.g = {
				$: rootTag === 3 ? 0 : 1,
				b: proc.f.b,
				i: proc.g
			};
			proc.f = proc.f.d;
		}
	}
}



function _Process_sleep(time)
{
	return _Scheduler_binding(function(callback) {
		var id = setTimeout(function() {
			callback(_Scheduler_succeed(_Utils_Tuple0));
		}, time);

		return function() { clearTimeout(id); };
	});
}




// PROGRAMS


var _Platform_worker = F4(function(impl, flagDecoder, debugMetadata, args)
{
	return _Platform_initialize(
		flagDecoder,
		args,
		impl.d_,
		impl.ef,
		impl.ec,
		function() { return function() {} }
	);
});



// INITIALIZE A PROGRAM


function _Platform_initialize(flagDecoder, args, init, update, subscriptions, stepperBuilder)
{
	var result = A2(_Json_run, flagDecoder, _Json_wrap(args ? args['flags'] : undefined));
	$elm$core$Result$isOk(result) || _Debug_crash(2 /**_UNUSED/, _Json_errorToString(result.a) /**/);
	var managers = {};
	var initPair = init(result.a);
	var model = initPair.a;
	var stepper = stepperBuilder(sendToApp, model);
	var ports = _Platform_setupEffects(managers, sendToApp);

	function sendToApp(msg, viewMetadata)
	{
		var pair = A2(update, msg, model);
		stepper(model = pair.a, viewMetadata);
		_Platform_enqueueEffects(managers, pair.b, subscriptions(model));
	}

	_Platform_enqueueEffects(managers, initPair.b, subscriptions(model));

	return ports ? { ports: ports } : {};
}



// TRACK PRELOADS
//
// This is used by code in elm/browser and elm/http
// to register any HTTP requests that are triggered by init.
//


var _Platform_preload;


function _Platform_registerPreload(url)
{
	_Platform_preload.add(url);
}



// EFFECT MANAGERS


var _Platform_effectManagers = {};


function _Platform_setupEffects(managers, sendToApp)
{
	var ports;

	// setup all necessary effect managers
	for (var key in _Platform_effectManagers)
	{
		var manager = _Platform_effectManagers[key];

		if (manager.a)
		{
			ports = ports || {};
			ports[key] = manager.a(key, sendToApp);
		}

		managers[key] = _Platform_instantiateManager(manager, sendToApp);
	}

	return ports;
}


function _Platform_createManager(init, onEffects, onSelfMsg, cmdMap, subMap)
{
	return {
		b: init,
		c: onEffects,
		d: onSelfMsg,
		e: cmdMap,
		f: subMap
	};
}


function _Platform_instantiateManager(info, sendToApp)
{
	var router = {
		g: sendToApp,
		h: undefined
	};

	var onEffects = info.c;
	var onSelfMsg = info.d;
	var cmdMap = info.e;
	var subMap = info.f;

	function loop(state)
	{
		return A2(_Scheduler_andThen, loop, _Scheduler_receive(function(msg)
		{
			var value = msg.a;

			if (msg.$ === 0)
			{
				return A3(onSelfMsg, router, value, state);
			}

			return cmdMap && subMap
				? A4(onEffects, router, value.i, value.j, state)
				: A3(onEffects, router, cmdMap ? value.i : value.j, state);
		}));
	}

	return router.h = _Scheduler_rawSpawn(A2(_Scheduler_andThen, loop, info.b));
}



// ROUTING


var _Platform_sendToApp = F2(function(router, msg)
{
	return _Scheduler_binding(function(callback)
	{
		router.g(msg);
		callback(_Scheduler_succeed(_Utils_Tuple0));
	});
});


var _Platform_sendToSelf = F2(function(router, msg)
{
	return A2(_Scheduler_send, router.h, {
		$: 0,
		a: msg
	});
});



// BAGS


function _Platform_leaf(home)
{
	return function(value)
	{
		return {
			$: 1,
			k: home,
			l: value
		};
	};
}


function _Platform_batch(list)
{
	return {
		$: 2,
		m: list
	};
}


var _Platform_map = F2(function(tagger, bag)
{
	return {
		$: 3,
		n: tagger,
		o: bag
	}
});



// PIPE BAGS INTO EFFECT MANAGERS
//
// Effects must be queued!
//
// Say your init contains a synchronous command, like Time.now or Time.here
//
//   - This will produce a batch of effects (FX_1)
//   - The synchronous task triggers the subsequent `update` call
//   - This will produce a batch of effects (FX_2)
//
// If we just start dispatching FX_2, subscriptions from FX_2 can be processed
// before subscriptions from FX_1. No good! Earlier versions of this code had
// this problem, leading to these reports:
//
//   https://github.com/elm/core/issues/980
//   https://github.com/elm/core/pull/981
//   https://github.com/elm/compiler/issues/1776
//
// The queue is necessary to avoid ordering issues for synchronous commands.


// Why use true/false here? Why not just check the length of the queue?
// The goal is to detect "are we currently dispatching effects?" If we
// are, we need to bail and let the ongoing while loop handle things.
//
// Now say the queue has 1 element. When we dequeue the final element,
// the queue will be empty, but we are still actively dispatching effects.
// So you could get queue jumping in a really tricky category of cases.
//
var _Platform_effectsQueue = [];
var _Platform_effectsActive = false;


function _Platform_enqueueEffects(managers, cmdBag, subBag)
{
	_Platform_effectsQueue.push({ p: managers, q: cmdBag, r: subBag });

	if (_Platform_effectsActive) return;

	_Platform_effectsActive = true;
	for (var fx; fx = _Platform_effectsQueue.shift(); )
	{
		_Platform_dispatchEffects(fx.p, fx.q, fx.r);
	}
	_Platform_effectsActive = false;
}


function _Platform_dispatchEffects(managers, cmdBag, subBag)
{
	var effectsDict = {};
	_Platform_gatherEffects(true, cmdBag, effectsDict, null);
	_Platform_gatherEffects(false, subBag, effectsDict, null);

	for (var home in managers)
	{
		_Scheduler_rawSend(managers[home], {
			$: 'fx',
			a: effectsDict[home] || { i: _List_Nil, j: _List_Nil }
		});
	}
}


function _Platform_gatherEffects(isCmd, bag, effectsDict, taggers)
{
	switch (bag.$)
	{
		case 1:
			var home = bag.k;
			var effect = _Platform_toEffect(isCmd, home, taggers, bag.l);
			effectsDict[home] = _Platform_insert(isCmd, effect, effectsDict[home]);
			return;

		case 2:
			for (var list = bag.m; list.b; list = list.b) // WHILE_CONS
			{
				_Platform_gatherEffects(isCmd, list.a, effectsDict, taggers);
			}
			return;

		case 3:
			_Platform_gatherEffects(isCmd, bag.o, effectsDict, {
				s: bag.n,
				t: taggers
			});
			return;
	}
}


function _Platform_toEffect(isCmd, home, taggers, value)
{
	function applyTaggers(x)
	{
		for (var temp = taggers; temp; temp = temp.t)
		{
			x = temp.s(x);
		}
		return x;
	}

	var map = isCmd
		? _Platform_effectManagers[home].e
		: _Platform_effectManagers[home].f;

	return A2(map, applyTaggers, value)
}


function _Platform_insert(isCmd, newEffect, effects)
{
	effects = effects || { i: _List_Nil, j: _List_Nil };

	isCmd
		? (effects.i = _List_Cons(newEffect, effects.i))
		: (effects.j = _List_Cons(newEffect, effects.j));

	return effects;
}



// PORTS


function _Platform_checkPortName(name)
{
	if (_Platform_effectManagers[name])
	{
		_Debug_crash(3, name)
	}
}



// OUTGOING PORTS


function _Platform_outgoingPort(name, converter)
{
	_Platform_checkPortName(name);
	_Platform_effectManagers[name] = {
		e: _Platform_outgoingPortMap,
		u: converter,
		a: _Platform_setupOutgoingPort
	};
	return _Platform_leaf(name);
}


var _Platform_outgoingPortMap = F2(function(tagger, value) { return value; });


function _Platform_setupOutgoingPort(name)
{
	var subs = [];
	var converter = _Platform_effectManagers[name].u;

	// CREATE MANAGER

	var init = _Process_sleep(0);

	_Platform_effectManagers[name].b = init;
	_Platform_effectManagers[name].c = F3(function(router, cmdList, state)
	{
		for ( ; cmdList.b; cmdList = cmdList.b) // WHILE_CONS
		{
			// grab a separate reference to subs in case unsubscribe is called
			var currentSubs = subs;
			var value = _Json_unwrap(converter(cmdList.a));
			for (var i = 0; i < currentSubs.length; i++)
			{
				currentSubs[i](value);
			}
		}
		return init;
	});

	// PUBLIC API

	function subscribe(callback)
	{
		subs.push(callback);
	}

	function unsubscribe(callback)
	{
		// copy subs into a new array in case unsubscribe is called within a
		// subscribed callback
		subs = subs.slice();
		var index = subs.indexOf(callback);
		if (index >= 0)
		{
			subs.splice(index, 1);
		}
	}

	return {
		subscribe: subscribe,
		unsubscribe: unsubscribe
	};
}



// INCOMING PORTS


function _Platform_incomingPort(name, converter)
{
	_Platform_checkPortName(name);
	_Platform_effectManagers[name] = {
		f: _Platform_incomingPortMap,
		u: converter,
		a: _Platform_setupIncomingPort
	};
	return _Platform_leaf(name);
}


var _Platform_incomingPortMap = F2(function(tagger, finalTagger)
{
	return function(value)
	{
		return tagger(finalTagger(value));
	};
});


function _Platform_setupIncomingPort(name, sendToApp)
{
	var subs = _List_Nil;
	var converter = _Platform_effectManagers[name].u;

	// CREATE MANAGER

	var init = _Scheduler_succeed(null);

	_Platform_effectManagers[name].b = init;
	_Platform_effectManagers[name].c = F3(function(router, subList, state)
	{
		subs = subList;
		return init;
	});

	// PUBLIC API

	function send(incomingValue)
	{
		var result = A2(_Json_run, converter, _Json_wrap(incomingValue));

		$elm$core$Result$isOk(result) || _Debug_crash(4, name, result.a);

		var value = result.a;
		for (var temp = subs; temp.b; temp = temp.b) // WHILE_CONS
		{
			sendToApp(temp.a(value));
		}
	}

	return { send: send };
}



// EXPORT ELM MODULES
//
// Have DEBUG and PROD versions so that we can (1) give nicer errors in
// debug mode and (2) not pay for the bits needed for that in prod mode.
//


function _Platform_export(exports)
{
	scope['Elm']
		? _Platform_mergeExportsProd(scope['Elm'], exports)
		: scope['Elm'] = exports;
}


function _Platform_mergeExportsProd(obj, exports)
{
	for (var name in exports)
	{
		(name in obj)
			? (name == 'init')
				? _Debug_crash(6)
				: _Platform_mergeExportsProd(obj[name], exports[name])
			: (obj[name] = exports[name]);
	}
}


function _Platform_export_UNUSED(exports)
{
	scope['Elm']
		? _Platform_mergeExportsDebug('Elm', scope['Elm'], exports)
		: scope['Elm'] = exports;
}


function _Platform_mergeExportsDebug(moduleName, obj, exports)
{
	for (var name in exports)
	{
		(name in obj)
			? (name == 'init')
				? _Debug_crash(6, moduleName)
				: _Platform_mergeExportsDebug(moduleName + '.' + name, obj[name], exports[name])
			: (obj[name] = exports[name]);
	}
}




// HELPERS


var _VirtualDom_divertHrefToApp;

var _VirtualDom_doc = typeof document !== 'undefined' ? document : {};


function _VirtualDom_appendChild(parent, child)
{
	parent.appendChild(child);
}

var _VirtualDom_init = F4(function(virtualNode, flagDecoder, debugMetadata, args)
{
	// NOTE: this function needs _Platform_export available to work

	/**/
	var node = args['node'];
	//*/
	/**_UNUSED/
	var node = args && args['node'] ? args['node'] : _Debug_crash(0);
	//*/

	node.parentNode.replaceChild(
		_VirtualDom_render(virtualNode, function() {}),
		node
	);

	return {};
});



// TEXT


function _VirtualDom_text(string)
{
	return {
		$: 0,
		a: string
	};
}



// NODE


var _VirtualDom_nodeNS = F2(function(namespace, tag)
{
	return F2(function(factList, kidList)
	{
		for (var kids = [], descendantsCount = 0; kidList.b; kidList = kidList.b) // WHILE_CONS
		{
			var kid = kidList.a;
			descendantsCount += (kid.b || 0);
			kids.push(kid);
		}
		descendantsCount += kids.length;

		return {
			$: 1,
			c: tag,
			d: _VirtualDom_organizeFacts(factList),
			e: kids,
			f: namespace,
			b: descendantsCount
		};
	});
});


var _VirtualDom_node = _VirtualDom_nodeNS(undefined);



// KEYED NODE


var _VirtualDom_keyedNodeNS = F2(function(namespace, tag)
{
	return F2(function(factList, kidList)
	{
		for (var kids = [], descendantsCount = 0; kidList.b; kidList = kidList.b) // WHILE_CONS
		{
			var kid = kidList.a;
			descendantsCount += (kid.b.b || 0);
			kids.push(kid);
		}
		descendantsCount += kids.length;

		return {
			$: 2,
			c: tag,
			d: _VirtualDom_organizeFacts(factList),
			e: kids,
			f: namespace,
			b: descendantsCount
		};
	});
});


var _VirtualDom_keyedNode = _VirtualDom_keyedNodeNS(undefined);



// CUSTOM


function _VirtualDom_custom(factList, model, render, diff)
{
	return {
		$: 3,
		d: _VirtualDom_organizeFacts(factList),
		g: model,
		h: render,
		i: diff
	};
}



// MAP


var _VirtualDom_map = F2(function(tagger, node)
{
	return {
		$: 4,
		j: tagger,
		k: node,
		b: 1 + (node.b || 0)
	};
});



// LAZY


function _VirtualDom_thunk(refs, thunk)
{
	return {
		$: 5,
		l: refs,
		m: thunk,
		k: undefined
	};
}

var _VirtualDom_lazy = F2(function(func, a)
{
	return _VirtualDom_thunk([func, a], function() {
		return func(a);
	});
});

var _VirtualDom_lazy2 = F3(function(func, a, b)
{
	return _VirtualDom_thunk([func, a, b], function() {
		return A2(func, a, b);
	});
});

var _VirtualDom_lazy3 = F4(function(func, a, b, c)
{
	return _VirtualDom_thunk([func, a, b, c], function() {
		return A3(func, a, b, c);
	});
});

var _VirtualDom_lazy4 = F5(function(func, a, b, c, d)
{
	return _VirtualDom_thunk([func, a, b, c, d], function() {
		return A4(func, a, b, c, d);
	});
});

var _VirtualDom_lazy5 = F6(function(func, a, b, c, d, e)
{
	return _VirtualDom_thunk([func, a, b, c, d, e], function() {
		return A5(func, a, b, c, d, e);
	});
});

var _VirtualDom_lazy6 = F7(function(func, a, b, c, d, e, f)
{
	return _VirtualDom_thunk([func, a, b, c, d, e, f], function() {
		return A6(func, a, b, c, d, e, f);
	});
});

var _VirtualDom_lazy7 = F8(function(func, a, b, c, d, e, f, g)
{
	return _VirtualDom_thunk([func, a, b, c, d, e, f, g], function() {
		return A7(func, a, b, c, d, e, f, g);
	});
});

var _VirtualDom_lazy8 = F9(function(func, a, b, c, d, e, f, g, h)
{
	return _VirtualDom_thunk([func, a, b, c, d, e, f, g, h], function() {
		return A8(func, a, b, c, d, e, f, g, h);
	});
});



// FACTS


var _VirtualDom_on = F2(function(key, handler)
{
	return {
		$: 'a0',
		n: key,
		o: handler
	};
});
var _VirtualDom_style = F2(function(key, value)
{
	return {
		$: 'a1',
		n: key,
		o: value
	};
});
var _VirtualDom_property = F2(function(key, value)
{
	return {
		$: 'a2',
		n: key,
		o: value
	};
});
var _VirtualDom_attribute = F2(function(key, value)
{
	return {
		$: 'a3',
		n: key,
		o: value
	};
});
var _VirtualDom_attributeNS = F3(function(namespace, key, value)
{
	return {
		$: 'a4',
		n: key,
		o: { f: namespace, o: value }
	};
});



// XSS ATTACK VECTOR CHECKS
//
// For some reason, tabs can appear in href protocols and it still works.
// So '\tjava\tSCRIPT:alert("!!!")' and 'javascript:alert("!!!")' are the same
// in practice. That is why _VirtualDom_RE_js and _VirtualDom_RE_js_html look
// so freaky.
//
// Pulling the regular expressions out to the top level gives a slight speed
// boost in small benchmarks (4-10%) but hoisting values to reduce allocation
// can be unpredictable in large programs where JIT may have a harder time with
// functions are not fully self-contained. The benefit is more that the js and
// js_html ones are so weird that I prefer to see them near each other.


var _VirtualDom_RE_script = /^script$/i;
var _VirtualDom_RE_on_formAction = /^(on|formAction$)/i;
var _VirtualDom_RE_js = /^\s*j\s*a\s*v\s*a\s*s\s*c\s*r\s*i\s*p\s*t\s*:/i;
var _VirtualDom_RE_js_html = /^\s*(j\s*a\s*v\s*a\s*s\s*c\s*r\s*i\s*p\s*t\s*:|d\s*a\s*t\s*a\s*:\s*t\s*e\s*x\s*t\s*\/\s*h\s*t\s*m\s*l\s*(,|;))/i;


function _VirtualDom_noScript(tag)
{
	return _VirtualDom_RE_script.test(tag) ? 'p' : tag;
}

function _VirtualDom_noOnOrFormAction(key)
{
	return _VirtualDom_RE_on_formAction.test(key) ? 'data-' + key : key;
}

function _VirtualDom_noInnerHtmlOrFormAction(key)
{
	return key == 'innerHTML' || key == 'formAction' ? 'data-' + key : key;
}

function _VirtualDom_noJavaScriptUri(value)
{
	return _VirtualDom_RE_js.test(value)
		? /**/''//*//**_UNUSED/'javascript:alert("This is an XSS vector. Please use ports or web components instead.")'//*/
		: value;
}

function _VirtualDom_noJavaScriptOrHtmlUri(value)
{
	return _VirtualDom_RE_js_html.test(value)
		? /**/''//*//**_UNUSED/'javascript:alert("This is an XSS vector. Please use ports or web components instead.")'//*/
		: value;
}

function _VirtualDom_noJavaScriptOrHtmlJson(value)
{
	return (typeof _Json_unwrap(value) === 'string' && _VirtualDom_RE_js_html.test(_Json_unwrap(value)))
		? _Json_wrap(
			/**/''//*//**_UNUSED/'javascript:alert("This is an XSS vector. Please use ports or web components instead.")'//*/
		) : value;
}



// MAP FACTS


var _VirtualDom_mapAttribute = F2(function(func, attr)
{
	return (attr.$ === 'a0')
		? A2(_VirtualDom_on, attr.n, _VirtualDom_mapHandler(func, attr.o))
		: attr;
});

function _VirtualDom_mapHandler(func, handler)
{
	var tag = $elm$virtual_dom$VirtualDom$toHandlerInt(handler);

	// 0 = Normal
	// 1 = MayStopPropagation
	// 2 = MayPreventDefault
	// 3 = Custom

	return {
		$: handler.$,
		a:
			!tag
				? A2($elm$json$Json$Decode$map, func, handler.a)
				:
			A3($elm$json$Json$Decode$map2,
				tag < 3
					? _VirtualDom_mapEventTuple
					: _VirtualDom_mapEventRecord,
				$elm$json$Json$Decode$succeed(func),
				handler.a
			)
	};
}

var _VirtualDom_mapEventTuple = F2(function(func, tuple)
{
	return _Utils_Tuple2(func(tuple.a), tuple.b);
});

var _VirtualDom_mapEventRecord = F2(function(func, record)
{
	return {
		a8: func(record.a8),
		cj: record.cj,
		ca: record.ca
	}
});



// ORGANIZE FACTS


function _VirtualDom_organizeFacts(factList)
{
	for (var facts = {}; factList.b; factList = factList.b) // WHILE_CONS
	{
		var entry = factList.a;

		var tag = entry.$;
		var key = entry.n;
		var value = entry.o;

		if (tag === 'a2')
		{
			(key === 'className')
				? _VirtualDom_addClass(facts, key, _Json_unwrap(value))
				: facts[key] = _Json_unwrap(value);

			continue;
		}

		var subFacts = facts[tag] || (facts[tag] = {});
		(tag === 'a3' && key === 'class')
			? _VirtualDom_addClass(subFacts, key, value)
			: subFacts[key] = value;
	}

	return facts;
}

function _VirtualDom_addClass(object, key, newClass)
{
	var classes = object[key];
	object[key] = classes ? classes + ' ' + newClass : newClass;
}



// RENDER


function _VirtualDom_render(vNode, eventNode)
{
	var tag = vNode.$;

	if (tag === 5)
	{
		return _VirtualDom_render(vNode.k || (vNode.k = vNode.m()), eventNode);
	}

	if (tag === 0)
	{
		return _VirtualDom_doc.createTextNode(vNode.a);
	}

	if (tag === 4)
	{
		var subNode = vNode.k;
		var tagger = vNode.j;

		while (subNode.$ === 4)
		{
			typeof tagger !== 'object'
				? tagger = [tagger, subNode.j]
				: tagger.push(subNode.j);

			subNode = subNode.k;
		}

		var subEventRoot = { j: tagger, p: eventNode };
		var domNode = _VirtualDom_render(subNode, subEventRoot);
		domNode.elm_event_node_ref = subEventRoot;
		return domNode;
	}

	if (tag === 3)
	{
		var domNode = vNode.h(vNode.g);
		_VirtualDom_applyFacts(domNode, eventNode, vNode.d);
		return domNode;
	}

	// at this point `tag` must be 1 or 2

	var domNode = vNode.f
		? _VirtualDom_doc.createElementNS(vNode.f, vNode.c)
		: _VirtualDom_doc.createElement(vNode.c);

	if (_VirtualDom_divertHrefToApp && vNode.c == 'a')
	{
		domNode.addEventListener('click', _VirtualDom_divertHrefToApp(domNode));
	}

	_VirtualDom_applyFacts(domNode, eventNode, vNode.d);

	for (var kids = vNode.e, i = 0; i < kids.length; i++)
	{
		_VirtualDom_appendChild(domNode, _VirtualDom_render(tag === 1 ? kids[i] : kids[i].b, eventNode));
	}

	return domNode;
}



// APPLY FACTS


function _VirtualDom_applyFacts(domNode, eventNode, facts)
{
	for (var key in facts)
	{
		var value = facts[key];

		key === 'a1'
			? _VirtualDom_applyStyles(domNode, value)
			:
		key === 'a0'
			? _VirtualDom_applyEvents(domNode, eventNode, value)
			:
		key === 'a3'
			? _VirtualDom_applyAttrs(domNode, value)
			:
		key === 'a4'
			? _VirtualDom_applyAttrsNS(domNode, value)
			:
		((key !== 'value' && key !== 'checked') || domNode[key] !== value) && (domNode[key] = value);
	}
}



// APPLY STYLES


function _VirtualDom_applyStyles(domNode, styles)
{
	var domNodeStyle = domNode.style;

	for (var key in styles)
	{
		domNodeStyle[key] = styles[key];
	}
}



// APPLY ATTRS


function _VirtualDom_applyAttrs(domNode, attrs)
{
	for (var key in attrs)
	{
		var value = attrs[key];
		typeof value !== 'undefined'
			? domNode.setAttribute(key, value)
			: domNode.removeAttribute(key);
	}
}



// APPLY NAMESPACED ATTRS


function _VirtualDom_applyAttrsNS(domNode, nsAttrs)
{
	for (var key in nsAttrs)
	{
		var pair = nsAttrs[key];
		var namespace = pair.f;
		var value = pair.o;

		typeof value !== 'undefined'
			? domNode.setAttributeNS(namespace, key, value)
			: domNode.removeAttributeNS(namespace, key);
	}
}



// APPLY EVENTS


function _VirtualDom_applyEvents(domNode, eventNode, events)
{
	var allCallbacks = domNode.elmFs || (domNode.elmFs = {});

	for (var key in events)
	{
		var newHandler = events[key];
		var oldCallback = allCallbacks[key];

		if (!newHandler)
		{
			domNode.removeEventListener(key, oldCallback);
			allCallbacks[key] = undefined;
			continue;
		}

		if (oldCallback)
		{
			var oldHandler = oldCallback.q;
			if (oldHandler.$ === newHandler.$)
			{
				oldCallback.q = newHandler;
				continue;
			}
			domNode.removeEventListener(key, oldCallback);
		}

		oldCallback = _VirtualDom_makeCallback(eventNode, newHandler);
		domNode.addEventListener(key, oldCallback,
			_VirtualDom_passiveSupported
			&& { passive: $elm$virtual_dom$VirtualDom$toHandlerInt(newHandler) < 2 }
		);
		allCallbacks[key] = oldCallback;
	}
}



// PASSIVE EVENTS


var _VirtualDom_passiveSupported;

try
{
	window.addEventListener('t', null, Object.defineProperty({}, 'passive', {
		get: function() { _VirtualDom_passiveSupported = true; }
	}));
}
catch(e) {}



// EVENT HANDLERS


function _VirtualDom_makeCallback(eventNode, initialHandler)
{
	function callback(event)
	{
		var handler = callback.q;
		var result = _Json_runHelp(handler.a, event);

		if (!$elm$core$Result$isOk(result))
		{
			return;
		}

		var tag = $elm$virtual_dom$VirtualDom$toHandlerInt(handler);

		// 0 = Normal
		// 1 = MayStopPropagation
		// 2 = MayPreventDefault
		// 3 = Custom

		var value = result.a;
		var message = !tag ? value : tag < 3 ? value.a : value.a8;
		var stopPropagation = tag == 1 ? value.b : tag == 3 && value.cj;
		var currentEventNode = (
			stopPropagation && event.stopPropagation(),
			(tag == 2 ? value.b : tag == 3 && value.ca) && event.preventDefault(),
			eventNode
		);
		var tagger;
		var i;
		while (tagger = currentEventNode.j)
		{
			if (typeof tagger == 'function')
			{
				message = tagger(message);
			}
			else
			{
				for (var i = tagger.length; i--; )
				{
					message = tagger[i](message);
				}
			}
			currentEventNode = currentEventNode.p;
		}
		currentEventNode(message, stopPropagation); // stopPropagation implies isSync
	}

	callback.q = initialHandler;

	return callback;
}

function _VirtualDom_equalEvents(x, y)
{
	return x.$ == y.$ && _Json_equality(x.a, y.a);
}



// DIFF


// TODO: Should we do patches like in iOS?
//
// type Patch
//   = At Int Patch
//   | Batch (List Patch)
//   | Change ...
//
// How could it not be better?
//
function _VirtualDom_diff(x, y)
{
	var patches = [];
	_VirtualDom_diffHelp(x, y, patches, 0);
	return patches;
}


function _VirtualDom_pushPatch(patches, type, index, data)
{
	var patch = {
		$: type,
		r: index,
		s: data,
		t: undefined,
		u: undefined
	};
	patches.push(patch);
	return patch;
}


function _VirtualDom_diffHelp(x, y, patches, index)
{
	if (x === y)
	{
		return;
	}

	var xType = x.$;
	var yType = y.$;

	// Bail if you run into different types of nodes. Implies that the
	// structure has changed significantly and it's not worth a diff.
	if (xType !== yType)
	{
		if (xType === 1 && yType === 2)
		{
			y = _VirtualDom_dekey(y);
			yType = 1;
		}
		else
		{
			_VirtualDom_pushPatch(patches, 0, index, y);
			return;
		}
	}

	// Now we know that both nodes are the same $.
	switch (yType)
	{
		case 5:
			var xRefs = x.l;
			var yRefs = y.l;
			var i = xRefs.length;
			var same = i === yRefs.length;
			while (same && i--)
			{
				same = xRefs[i] === yRefs[i];
			}
			if (same)
			{
				y.k = x.k;
				return;
			}
			y.k = y.m();
			var subPatches = [];
			_VirtualDom_diffHelp(x.k, y.k, subPatches, 0);
			subPatches.length > 0 && _VirtualDom_pushPatch(patches, 1, index, subPatches);
			return;

		case 4:
			// gather nested taggers
			var xTaggers = x.j;
			var yTaggers = y.j;
			var nesting = false;

			var xSubNode = x.k;
			while (xSubNode.$ === 4)
			{
				nesting = true;

				typeof xTaggers !== 'object'
					? xTaggers = [xTaggers, xSubNode.j]
					: xTaggers.push(xSubNode.j);

				xSubNode = xSubNode.k;
			}

			var ySubNode = y.k;
			while (ySubNode.$ === 4)
			{
				nesting = true;

				typeof yTaggers !== 'object'
					? yTaggers = [yTaggers, ySubNode.j]
					: yTaggers.push(ySubNode.j);

				ySubNode = ySubNode.k;
			}

			// Just bail if different numbers of taggers. This implies the
			// structure of the virtual DOM has changed.
			if (nesting && xTaggers.length !== yTaggers.length)
			{
				_VirtualDom_pushPatch(patches, 0, index, y);
				return;
			}

			// check if taggers are "the same"
			if (nesting ? !_VirtualDom_pairwiseRefEqual(xTaggers, yTaggers) : xTaggers !== yTaggers)
			{
				_VirtualDom_pushPatch(patches, 2, index, yTaggers);
			}

			// diff everything below the taggers
			_VirtualDom_diffHelp(xSubNode, ySubNode, patches, index + 1);
			return;

		case 0:
			if (x.a !== y.a)
			{
				_VirtualDom_pushPatch(patches, 3, index, y.a);
			}
			return;

		case 1:
			_VirtualDom_diffNodes(x, y, patches, index, _VirtualDom_diffKids);
			return;

		case 2:
			_VirtualDom_diffNodes(x, y, patches, index, _VirtualDom_diffKeyedKids);
			return;

		case 3:
			if (x.h !== y.h)
			{
				_VirtualDom_pushPatch(patches, 0, index, y);
				return;
			}

			var factsDiff = _VirtualDom_diffFacts(x.d, y.d);
			factsDiff && _VirtualDom_pushPatch(patches, 4, index, factsDiff);

			var patch = y.i(x.g, y.g);
			patch && _VirtualDom_pushPatch(patches, 5, index, patch);

			return;
	}
}

// assumes the incoming arrays are the same length
function _VirtualDom_pairwiseRefEqual(as, bs)
{
	for (var i = 0; i < as.length; i++)
	{
		if (as[i] !== bs[i])
		{
			return false;
		}
	}

	return true;
}

function _VirtualDom_diffNodes(x, y, patches, index, diffKids)
{
	// Bail if obvious indicators have changed. Implies more serious
	// structural changes such that it's not worth it to diff.
	if (x.c !== y.c || x.f !== y.f)
	{
		_VirtualDom_pushPatch(patches, 0, index, y);
		return;
	}

	var factsDiff = _VirtualDom_diffFacts(x.d, y.d);
	factsDiff && _VirtualDom_pushPatch(patches, 4, index, factsDiff);

	diffKids(x, y, patches, index);
}



// DIFF FACTS


// TODO Instead of creating a new diff object, it's possible to just test if
// there *is* a diff. During the actual patch, do the diff again and make the
// modifications directly. This way, there's no new allocations. Worth it?
function _VirtualDom_diffFacts(x, y, category)
{
	var diff;

	// look for changes and removals
	for (var xKey in x)
	{
		if (xKey === 'a1' || xKey === 'a0' || xKey === 'a3' || xKey === 'a4')
		{
			var subDiff = _VirtualDom_diffFacts(x[xKey], y[xKey] || {}, xKey);
			if (subDiff)
			{
				diff = diff || {};
				diff[xKey] = subDiff;
			}
			continue;
		}

		// remove if not in the new facts
		if (!(xKey in y))
		{
			diff = diff || {};
			diff[xKey] =
				!category
					? (typeof x[xKey] === 'string' ? '' : null)
					:
				(category === 'a1')
					? ''
					:
				(category === 'a0' || category === 'a3')
					? undefined
					:
				{ f: x[xKey].f, o: undefined };

			continue;
		}

		var xValue = x[xKey];
		var yValue = y[xKey];

		// reference equal, so don't worry about it
		if (xValue === yValue && xKey !== 'value' && xKey !== 'checked'
			|| category === 'a0' && _VirtualDom_equalEvents(xValue, yValue))
		{
			continue;
		}

		diff = diff || {};
		diff[xKey] = yValue;
	}

	// add new stuff
	for (var yKey in y)
	{
		if (!(yKey in x))
		{
			diff = diff || {};
			diff[yKey] = y[yKey];
		}
	}

	return diff;
}



// DIFF KIDS


function _VirtualDom_diffKids(xParent, yParent, patches, index)
{
	var xKids = xParent.e;
	var yKids = yParent.e;

	var xLen = xKids.length;
	var yLen = yKids.length;

	// FIGURE OUT IF THERE ARE INSERTS OR REMOVALS

	if (xLen > yLen)
	{
		_VirtualDom_pushPatch(patches, 6, index, {
			v: yLen,
			i: xLen - yLen
		});
	}
	else if (xLen < yLen)
	{
		_VirtualDom_pushPatch(patches, 7, index, {
			v: xLen,
			e: yKids
		});
	}

	// PAIRWISE DIFF EVERYTHING ELSE

	for (var minLen = xLen < yLen ? xLen : yLen, i = 0; i < minLen; i++)
	{
		var xKid = xKids[i];
		_VirtualDom_diffHelp(xKid, yKids[i], patches, ++index);
		index += xKid.b || 0;
	}
}



// KEYED DIFF


function _VirtualDom_diffKeyedKids(xParent, yParent, patches, rootIndex)
{
	var localPatches = [];

	var changes = {}; // Dict String Entry
	var inserts = []; // Array { index : Int, entry : Entry }
	// type Entry = { tag : String, vnode : VNode, index : Int, data : _ }

	var xKids = xParent.e;
	var yKids = yParent.e;
	var xLen = xKids.length;
	var yLen = yKids.length;
	var xIndex = 0;
	var yIndex = 0;

	var index = rootIndex;

	while (xIndex < xLen && yIndex < yLen)
	{
		var x = xKids[xIndex];
		var y = yKids[yIndex];

		var xKey = x.a;
		var yKey = y.a;
		var xNode = x.b;
		var yNode = y.b;

		var newMatch = undefined;
		var oldMatch = undefined;

		// check if keys match

		if (xKey === yKey)
		{
			index++;
			_VirtualDom_diffHelp(xNode, yNode, localPatches, index);
			index += xNode.b || 0;

			xIndex++;
			yIndex++;
			continue;
		}

		// look ahead 1 to detect insertions and removals.

		var xNext = xKids[xIndex + 1];
		var yNext = yKids[yIndex + 1];

		if (xNext)
		{
			var xNextKey = xNext.a;
			var xNextNode = xNext.b;
			oldMatch = yKey === xNextKey;
		}

		if (yNext)
		{
			var yNextKey = yNext.a;
			var yNextNode = yNext.b;
			newMatch = xKey === yNextKey;
		}


		// swap x and y
		if (newMatch && oldMatch)
		{
			index++;
			_VirtualDom_diffHelp(xNode, yNextNode, localPatches, index);
			_VirtualDom_insertNode(changes, localPatches, xKey, yNode, yIndex, inserts);
			index += xNode.b || 0;

			index++;
			_VirtualDom_removeNode(changes, localPatches, xKey, xNextNode, index);
			index += xNextNode.b || 0;

			xIndex += 2;
			yIndex += 2;
			continue;
		}

		// insert y
		if (newMatch)
		{
			index++;
			_VirtualDom_insertNode(changes, localPatches, yKey, yNode, yIndex, inserts);
			_VirtualDom_diffHelp(xNode, yNextNode, localPatches, index);
			index += xNode.b || 0;

			xIndex += 1;
			yIndex += 2;
			continue;
		}

		// remove x
		if (oldMatch)
		{
			index++;
			_VirtualDom_removeNode(changes, localPatches, xKey, xNode, index);
			index += xNode.b || 0;

			index++;
			_VirtualDom_diffHelp(xNextNode, yNode, localPatches, index);
			index += xNextNode.b || 0;

			xIndex += 2;
			yIndex += 1;
			continue;
		}

		// remove x, insert y
		if (xNext && xNextKey === yNextKey)
		{
			index++;
			_VirtualDom_removeNode(changes, localPatches, xKey, xNode, index);
			_VirtualDom_insertNode(changes, localPatches, yKey, yNode, yIndex, inserts);
			index += xNode.b || 0;

			index++;
			_VirtualDom_diffHelp(xNextNode, yNextNode, localPatches, index);
			index += xNextNode.b || 0;

			xIndex += 2;
			yIndex += 2;
			continue;
		}

		break;
	}

	// eat up any remaining nodes with removeNode and insertNode

	while (xIndex < xLen)
	{
		index++;
		var x = xKids[xIndex];
		var xNode = x.b;
		_VirtualDom_removeNode(changes, localPatches, x.a, xNode, index);
		index += xNode.b || 0;
		xIndex++;
	}

	while (yIndex < yLen)
	{
		var endInserts = endInserts || [];
		var y = yKids[yIndex];
		_VirtualDom_insertNode(changes, localPatches, y.a, y.b, undefined, endInserts);
		yIndex++;
	}

	if (localPatches.length > 0 || inserts.length > 0 || endInserts)
	{
		_VirtualDom_pushPatch(patches, 8, rootIndex, {
			w: localPatches,
			x: inserts,
			y: endInserts
		});
	}
}



// CHANGES FROM KEYED DIFF


var _VirtualDom_POSTFIX = '_elmW6BL';


function _VirtualDom_insertNode(changes, localPatches, key, vnode, yIndex, inserts)
{
	var entry = changes[key];

	// never seen this key before
	if (!entry)
	{
		entry = {
			c: 0,
			z: vnode,
			r: yIndex,
			s: undefined
		};

		inserts.push({ r: yIndex, A: entry });
		changes[key] = entry;

		return;
	}

	// this key was removed earlier, a match!
	if (entry.c === 1)
	{
		inserts.push({ r: yIndex, A: entry });

		entry.c = 2;
		var subPatches = [];
		_VirtualDom_diffHelp(entry.z, vnode, subPatches, entry.r);
		entry.r = yIndex;
		entry.s.s = {
			w: subPatches,
			A: entry
		};

		return;
	}

	// this key has already been inserted or moved, a duplicate!
	_VirtualDom_insertNode(changes, localPatches, key + _VirtualDom_POSTFIX, vnode, yIndex, inserts);
}


function _VirtualDom_removeNode(changes, localPatches, key, vnode, index)
{
	var entry = changes[key];

	// never seen this key before
	if (!entry)
	{
		var patch = _VirtualDom_pushPatch(localPatches, 9, index, undefined);

		changes[key] = {
			c: 1,
			z: vnode,
			r: index,
			s: patch
		};

		return;
	}

	// this key was inserted earlier, a match!
	if (entry.c === 0)
	{
		entry.c = 2;
		var subPatches = [];
		_VirtualDom_diffHelp(vnode, entry.z, subPatches, index);

		_VirtualDom_pushPatch(localPatches, 9, index, {
			w: subPatches,
			A: entry
		});

		return;
	}

	// this key has already been removed or moved, a duplicate!
	_VirtualDom_removeNode(changes, localPatches, key + _VirtualDom_POSTFIX, vnode, index);
}



// ADD DOM NODES
//
// Each DOM node has an "index" assigned in order of traversal. It is important
// to minimize our crawl over the actual DOM, so these indexes (along with the
// descendantsCount of virtual nodes) let us skip touching entire subtrees of
// the DOM if we know there are no patches there.


function _VirtualDom_addDomNodes(domNode, vNode, patches, eventNode)
{
	_VirtualDom_addDomNodesHelp(domNode, vNode, patches, 0, 0, vNode.b, eventNode);
}


// assumes `patches` is non-empty and indexes increase monotonically.
function _VirtualDom_addDomNodesHelp(domNode, vNode, patches, i, low, high, eventNode)
{
	var patch = patches[i];
	var index = patch.r;

	while (index === low)
	{
		var patchType = patch.$;

		if (patchType === 1)
		{
			_VirtualDom_addDomNodes(domNode, vNode.k, patch.s, eventNode);
		}
		else if (patchType === 8)
		{
			patch.t = domNode;
			patch.u = eventNode;

			var subPatches = patch.s.w;
			if (subPatches.length > 0)
			{
				_VirtualDom_addDomNodesHelp(domNode, vNode, subPatches, 0, low, high, eventNode);
			}
		}
		else if (patchType === 9)
		{
			patch.t = domNode;
			patch.u = eventNode;

			var data = patch.s;
			if (data)
			{
				data.A.s = domNode;
				var subPatches = data.w;
				if (subPatches.length > 0)
				{
					_VirtualDom_addDomNodesHelp(domNode, vNode, subPatches, 0, low, high, eventNode);
				}
			}
		}
		else
		{
			patch.t = domNode;
			patch.u = eventNode;
		}

		i++;

		if (!(patch = patches[i]) || (index = patch.r) > high)
		{
			return i;
		}
	}

	var tag = vNode.$;

	if (tag === 4)
	{
		var subNode = vNode.k;

		while (subNode.$ === 4)
		{
			subNode = subNode.k;
		}

		return _VirtualDom_addDomNodesHelp(domNode, subNode, patches, i, low + 1, high, domNode.elm_event_node_ref);
	}

	// tag must be 1 or 2 at this point

	var vKids = vNode.e;
	var childNodes = domNode.childNodes;
	for (var j = 0; j < vKids.length; j++)
	{
		low++;
		var vKid = tag === 1 ? vKids[j] : vKids[j].b;
		var nextLow = low + (vKid.b || 0);
		if (low <= index && index <= nextLow)
		{
			i = _VirtualDom_addDomNodesHelp(childNodes[j], vKid, patches, i, low, nextLow, eventNode);
			if (!(patch = patches[i]) || (index = patch.r) > high)
			{
				return i;
			}
		}
		low = nextLow;
	}
	return i;
}



// APPLY PATCHES


function _VirtualDom_applyPatches(rootDomNode, oldVirtualNode, patches, eventNode)
{
	if (patches.length === 0)
	{
		return rootDomNode;
	}

	_VirtualDom_addDomNodes(rootDomNode, oldVirtualNode, patches, eventNode);
	return _VirtualDom_applyPatchesHelp(rootDomNode, patches);
}

function _VirtualDom_applyPatchesHelp(rootDomNode, patches)
{
	for (var i = 0; i < patches.length; i++)
	{
		var patch = patches[i];
		var localDomNode = patch.t
		var newNode = _VirtualDom_applyPatch(localDomNode, patch);
		if (localDomNode === rootDomNode)
		{
			rootDomNode = newNode;
		}
	}
	return rootDomNode;
}

function _VirtualDom_applyPatch(domNode, patch)
{
	switch (patch.$)
	{
		case 0:
			return _VirtualDom_applyPatchRedraw(domNode, patch.s, patch.u);

		case 4:
			_VirtualDom_applyFacts(domNode, patch.u, patch.s);
			return domNode;

		case 3:
			domNode.replaceData(0, domNode.length, patch.s);
			return domNode;

		case 1:
			return _VirtualDom_applyPatchesHelp(domNode, patch.s);

		case 2:
			if (domNode.elm_event_node_ref)
			{
				domNode.elm_event_node_ref.j = patch.s;
			}
			else
			{
				domNode.elm_event_node_ref = { j: patch.s, p: patch.u };
			}
			return domNode;

		case 6:
			var data = patch.s;
			for (var i = 0; i < data.i; i++)
			{
				domNode.removeChild(domNode.childNodes[data.v]);
			}
			return domNode;

		case 7:
			var data = patch.s;
			var kids = data.e;
			var i = data.v;
			var theEnd = domNode.childNodes[i];
			for (; i < kids.length; i++)
			{
				domNode.insertBefore(_VirtualDom_render(kids[i], patch.u), theEnd);
			}
			return domNode;

		case 9:
			var data = patch.s;
			if (!data)
			{
				domNode.parentNode.removeChild(domNode);
				return domNode;
			}
			var entry = data.A;
			if (typeof entry.r !== 'undefined')
			{
				domNode.parentNode.removeChild(domNode);
			}
			entry.s = _VirtualDom_applyPatchesHelp(domNode, data.w);
			return domNode;

		case 8:
			return _VirtualDom_applyPatchReorder(domNode, patch);

		case 5:
			return patch.s(domNode);

		default:
			_Debug_crash(10); // 'Ran into an unknown patch!'
	}
}


function _VirtualDom_applyPatchRedraw(domNode, vNode, eventNode)
{
	var parentNode = domNode.parentNode;
	var newNode = _VirtualDom_render(vNode, eventNode);

	if (!newNode.elm_event_node_ref)
	{
		newNode.elm_event_node_ref = domNode.elm_event_node_ref;
	}

	if (parentNode && newNode !== domNode)
	{
		parentNode.replaceChild(newNode, domNode);
	}
	return newNode;
}


function _VirtualDom_applyPatchReorder(domNode, patch)
{
	var data = patch.s;

	// remove end inserts
	var frag = _VirtualDom_applyPatchReorderEndInsertsHelp(data.y, patch);

	// removals
	domNode = _VirtualDom_applyPatchesHelp(domNode, data.w);

	// inserts
	var inserts = data.x;
	for (var i = 0; i < inserts.length; i++)
	{
		var insert = inserts[i];
		var entry = insert.A;
		var node = entry.c === 2
			? entry.s
			: _VirtualDom_render(entry.z, patch.u);
		domNode.insertBefore(node, domNode.childNodes[insert.r]);
	}

	// add end inserts
	if (frag)
	{
		_VirtualDom_appendChild(domNode, frag);
	}

	return domNode;
}


function _VirtualDom_applyPatchReorderEndInsertsHelp(endInserts, patch)
{
	if (!endInserts)
	{
		return;
	}

	var frag = _VirtualDom_doc.createDocumentFragment();
	for (var i = 0; i < endInserts.length; i++)
	{
		var insert = endInserts[i];
		var entry = insert.A;
		_VirtualDom_appendChild(frag, entry.c === 2
			? entry.s
			: _VirtualDom_render(entry.z, patch.u)
		);
	}
	return frag;
}


function _VirtualDom_virtualize(node)
{
	// TEXT NODES

	if (node.nodeType === 3)
	{
		return _VirtualDom_text(node.textContent);
	}


	// WEIRD NODES

	if (node.nodeType !== 1)
	{
		return _VirtualDom_text('');
	}


	// ELEMENT NODES

	var attrList = _List_Nil;
	var attrs = node.attributes;
	for (var i = attrs.length; i--; )
	{
		var attr = attrs[i];
		var name = attr.name;
		var value = attr.value;
		attrList = _List_Cons( A2(_VirtualDom_attribute, name, value), attrList );
	}

	var tag = node.tagName.toLowerCase();
	var kidList = _List_Nil;
	var kids = node.childNodes;

	for (var i = kids.length; i--; )
	{
		kidList = _List_Cons(_VirtualDom_virtualize(kids[i]), kidList);
	}
	return A3(_VirtualDom_node, tag, attrList, kidList);
}

function _VirtualDom_dekey(keyedNode)
{
	var keyedKids = keyedNode.e;
	var len = keyedKids.length;
	var kids = new Array(len);
	for (var i = 0; i < len; i++)
	{
		kids[i] = keyedKids[i].b;
	}

	return {
		$: 1,
		c: keyedNode.c,
		d: keyedNode.d,
		e: kids,
		f: keyedNode.f,
		b: keyedNode.b
	};
}




// ELEMENT


var _Debugger_element;

var _Browser_element = _Debugger_element || F4(function(impl, flagDecoder, debugMetadata, args)
{
	return _Platform_initialize(
		flagDecoder,
		args,
		impl.d_,
		impl.ef,
		impl.ec,
		function(sendToApp, initialModel) {
			var view = impl.eg;
			/**/
			var domNode = args['node'];
			//*/
			/**_UNUSED/
			var domNode = args && args['node'] ? args['node'] : _Debug_crash(0);
			//*/
			var currNode = _VirtualDom_virtualize(domNode);

			return _Browser_makeAnimator(initialModel, function(model)
			{
				var nextNode = view(model);
				var patches = _VirtualDom_diff(currNode, nextNode);
				domNode = _VirtualDom_applyPatches(domNode, currNode, patches, sendToApp);
				currNode = nextNode;
			});
		}
	);
});



// DOCUMENT


var _Debugger_document;

var _Browser_document = _Debugger_document || F4(function(impl, flagDecoder, debugMetadata, args)
{
	return _Platform_initialize(
		flagDecoder,
		args,
		impl.d_,
		impl.ef,
		impl.ec,
		function(sendToApp, initialModel) {
			var divertHrefToApp = impl.cd && impl.cd(sendToApp)
			var view = impl.eg;
			var title = _VirtualDom_doc.title;
			var bodyNode = _VirtualDom_doc.body;
			var currNode = _VirtualDom_virtualize(bodyNode);
			return _Browser_makeAnimator(initialModel, function(model)
			{
				_VirtualDom_divertHrefToApp = divertHrefToApp;
				var doc = view(model);
				var nextNode = _VirtualDom_node('body')(_List_Nil)(doc.j);
				var patches = _VirtualDom_diff(currNode, nextNode);
				bodyNode = _VirtualDom_applyPatches(bodyNode, currNode, patches, sendToApp);
				currNode = nextNode;
				_VirtualDom_divertHrefToApp = 0;
				(title !== doc.ee) && (_VirtualDom_doc.title = title = doc.ee);
			});
		}
	);
});



// ANIMATION


var _Browser_cancelAnimationFrame =
	typeof cancelAnimationFrame !== 'undefined'
		? cancelAnimationFrame
		: function(id) { clearTimeout(id); };

var _Browser_requestAnimationFrame =
	typeof requestAnimationFrame !== 'undefined'
		? requestAnimationFrame
		: function(callback) { return setTimeout(callback, 1000 / 60); };


function _Browser_makeAnimator(model, draw)
{
	draw(model);

	var state = 0;

	function updateIfNeeded()
	{
		state = state === 1
			? 0
			: ( _Browser_requestAnimationFrame(updateIfNeeded), draw(model), 1 );
	}

	return function(nextModel, isSync)
	{
		model = nextModel;

		isSync
			? ( draw(model),
				state === 2 && (state = 1)
				)
			: ( state === 0 && _Browser_requestAnimationFrame(updateIfNeeded),
				state = 2
				);
	};
}



// APPLICATION


function _Browser_application(impl)
{
	var onUrlChange = impl.d2;
	var onUrlRequest = impl.d3;
	var key = function() { key.a(onUrlChange(_Browser_getUrl())); };

	return _Browser_document({
		cd: function(sendToApp)
		{
			key.a = sendToApp;
			_Browser_window.addEventListener('popstate', key);
			_Browser_window.navigator.userAgent.indexOf('Trident') < 0 || _Browser_window.addEventListener('hashchange', key);

			return F2(function(domNode, event)
			{
				if (!event.ctrlKey && !event.metaKey && !event.shiftKey && event.button < 1 && !domNode.target && !domNode.hasAttribute('download'))
				{
					event.preventDefault();
					var href = domNode.href;
					var curr = _Browser_getUrl();
					var next = $elm$url$Url$fromString(href).a;
					sendToApp(onUrlRequest(
						(next
							&& curr.dl === next.dl
							&& curr.cX === next.cX
							&& curr.di.a === next.di.a
						)
							? $elm$browser$Browser$Internal(next)
							: $elm$browser$Browser$External(href)
					));
				}
			});
		},
		d_: function(flags)
		{
			return A3(impl.d_, flags, _Browser_getUrl(), key);
		},
		eg: impl.eg,
		ef: impl.ef,
		ec: impl.ec
	});
}

function _Browser_getUrl()
{
	return $elm$url$Url$fromString(_VirtualDom_doc.location.href).a || _Debug_crash(1);
}

var _Browser_go = F2(function(key, n)
{
	return A2($elm$core$Task$perform, $elm$core$Basics$never, _Scheduler_binding(function() {
		n && history.go(n);
		key();
	}));
});

var _Browser_pushUrl = F2(function(key, url)
{
	return A2($elm$core$Task$perform, $elm$core$Basics$never, _Scheduler_binding(function() {
		history.pushState({}, '', url);
		key();
	}));
});

var _Browser_replaceUrl = F2(function(key, url)
{
	return A2($elm$core$Task$perform, $elm$core$Basics$never, _Scheduler_binding(function() {
		history.replaceState({}, '', url);
		key();
	}));
});



// GLOBAL EVENTS


var _Browser_fakeNode = { addEventListener: function() {}, removeEventListener: function() {} };
var _Browser_doc = typeof document !== 'undefined' ? document : _Browser_fakeNode;
var _Browser_window = typeof window !== 'undefined' ? window : _Browser_fakeNode;

var _Browser_on = F3(function(node, eventName, sendToSelf)
{
	return _Scheduler_spawn(_Scheduler_binding(function(callback)
	{
		function handler(event)	{ _Scheduler_rawSpawn(sendToSelf(event)); }
		node.addEventListener(eventName, handler, _VirtualDom_passiveSupported && { passive: true });
		return function() { node.removeEventListener(eventName, handler); };
	}));
});

var _Browser_decodeEvent = F2(function(decoder, event)
{
	var result = _Json_runHelp(decoder, event);
	return $elm$core$Result$isOk(result) ? $elm$core$Maybe$Just(result.a) : $elm$core$Maybe$Nothing;
});



// PAGE VISIBILITY


function _Browser_visibilityInfo()
{
	return (typeof _VirtualDom_doc.hidden !== 'undefined')
		? { dY: 'hidden', dR: 'visibilitychange' }
		:
	(typeof _VirtualDom_doc.mozHidden !== 'undefined')
		? { dY: 'mozHidden', dR: 'mozvisibilitychange' }
		:
	(typeof _VirtualDom_doc.msHidden !== 'undefined')
		? { dY: 'msHidden', dR: 'msvisibilitychange' }
		:
	(typeof _VirtualDom_doc.webkitHidden !== 'undefined')
		? { dY: 'webkitHidden', dR: 'webkitvisibilitychange' }
		: { dY: 'hidden', dR: 'visibilitychange' };
}



// ANIMATION FRAMES


function _Browser_rAF()
{
	return _Scheduler_binding(function(callback)
	{
		var id = _Browser_requestAnimationFrame(function() {
			callback(_Scheduler_succeed(Date.now()));
		});

		return function() {
			_Browser_cancelAnimationFrame(id);
		};
	});
}


function _Browser_now()
{
	return _Scheduler_binding(function(callback)
	{
		callback(_Scheduler_succeed(Date.now()));
	});
}



// DOM STUFF


function _Browser_withNode(id, doStuff)
{
	return _Scheduler_binding(function(callback)
	{
		_Browser_requestAnimationFrame(function() {
			var node = document.getElementById(id);
			callback(node
				? _Scheduler_succeed(doStuff(node))
				: _Scheduler_fail($elm$browser$Browser$Dom$NotFound(id))
			);
		});
	});
}


function _Browser_withWindow(doStuff)
{
	return _Scheduler_binding(function(callback)
	{
		_Browser_requestAnimationFrame(function() {
			callback(_Scheduler_succeed(doStuff()));
		});
	});
}


// FOCUS and BLUR


var _Browser_call = F2(function(functionName, id)
{
	return _Browser_withNode(id, function(node) {
		node[functionName]();
		return _Utils_Tuple0;
	});
});



// WINDOW VIEWPORT


function _Browser_getViewport()
{
	return {
		dx: _Browser_getScene(),
		dG: {
			dM: _Browser_window.pageXOffset,
			dN: _Browser_window.pageYOffset,
			dI: _Browser_doc.documentElement.clientWidth,
			cW: _Browser_doc.documentElement.clientHeight
		}
	};
}

function _Browser_getScene()
{
	var body = _Browser_doc.body;
	var elem = _Browser_doc.documentElement;
	return {
		dI: Math.max(body.scrollWidth, body.offsetWidth, elem.scrollWidth, elem.offsetWidth, elem.clientWidth),
		cW: Math.max(body.scrollHeight, body.offsetHeight, elem.scrollHeight, elem.offsetHeight, elem.clientHeight)
	};
}

var _Browser_setViewport = F2(function(x, y)
{
	return _Browser_withWindow(function()
	{
		_Browser_window.scroll(x, y);
		return _Utils_Tuple0;
	});
});



// ELEMENT VIEWPORT


function _Browser_getViewportOf(id)
{
	return _Browser_withNode(id, function(node)
	{
		return {
			dx: {
				dI: node.scrollWidth,
				cW: node.scrollHeight
			},
			dG: {
				dM: node.scrollLeft,
				dN: node.scrollTop,
				dI: node.clientWidth,
				cW: node.clientHeight
			}
		};
	});
}


var _Browser_setViewportOf = F3(function(id, x, y)
{
	return _Browser_withNode(id, function(node)
	{
		node.scrollLeft = x;
		node.scrollTop = y;
		return _Utils_Tuple0;
	});
});



// ELEMENT


function _Browser_getElement(id)
{
	return _Browser_withNode(id, function(node)
	{
		var rect = node.getBoundingClientRect();
		var x = _Browser_window.pageXOffset;
		var y = _Browser_window.pageYOffset;
		return {
			dx: _Browser_getScene(),
			dG: {
				dM: x,
				dN: y,
				dI: _Browser_doc.documentElement.clientWidth,
				cW: _Browser_doc.documentElement.clientHeight
			},
			dV: {
				dM: x + rect.left,
				dN: y + rect.top,
				dI: rect.width,
				cW: rect.height
			}
		};
	});
}



// LOAD and RELOAD


function _Browser_reload(skipCache)
{
	return A2($elm$core$Task$perform, $elm$core$Basics$never, _Scheduler_binding(function(callback)
	{
		_VirtualDom_doc.location.reload(skipCache);
	}));
}

function _Browser_load(url)
{
	return A2($elm$core$Task$perform, $elm$core$Basics$never, _Scheduler_binding(function(callback)
	{
		try
		{
			_Browser_window.location = url;
		}
		catch(err)
		{
			// Only Firefox can throw a NS_ERROR_MALFORMED_URI exception here.
			// Other browsers reload the page, so let's be consistent about that.
			_VirtualDom_doc.location.reload(false);
		}
	}));
}



// SEND REQUEST

var _Http_toTask = F3(function(router, toTask, request)
{
	return _Scheduler_binding(function(callback)
	{
		function done(response) {
			callback(toTask(request.f.a(response)));
		}

		var xhr = new XMLHttpRequest();
		xhr.addEventListener('error', function() { done($elm$http$Http$NetworkError_); });
		xhr.addEventListener('timeout', function() { done($elm$http$Http$Timeout_); });
		xhr.addEventListener('load', function() { done(_Http_toResponse(request.f.b, xhr)); });
		$elm$core$Maybe$isJust(request.dF) && _Http_track(router, xhr, request.dF.a);

		try {
			xhr.open(request.d$, request.h, true);
		} catch (e) {
			return done($elm$http$Http$BadUrl_(request.h));
		}

		_Http_configureRequest(xhr, request);

		request.j.a && xhr.setRequestHeader('Content-Type', request.j.a);
		xhr.send(request.j.b);

		return function() { xhr.c = true; xhr.abort(); };
	});
});


// CONFIGURE

function _Http_configureRequest(xhr, request)
{
	for (var headers = request.cV; headers.b; headers = headers.b) // WHILE_CONS
	{
		xhr.setRequestHeader(headers.a.a, headers.a.b);
	}
	xhr.timeout = request.ed.a || 0;
	xhr.responseType = request.f.d;
	xhr.withCredentials = request.dP;
}


// RESPONSES

function _Http_toResponse(toBody, xhr)
{
	return A2(
		200 <= xhr.status && xhr.status < 300 ? $elm$http$Http$GoodStatus_ : $elm$http$Http$BadStatus_,
		_Http_toMetadata(xhr),
		toBody(xhr.response)
	);
}


// METADATA

function _Http_toMetadata(xhr)
{
	return {
		h: xhr.responseURL,
		ea: xhr.status,
		eb: xhr.statusText,
		cV: _Http_parseHeaders(xhr.getAllResponseHeaders())
	};
}


// HEADERS

function _Http_parseHeaders(rawHeaders)
{
	if (!rawHeaders)
	{
		return $elm$core$Dict$empty;
	}

	var headers = $elm$core$Dict$empty;
	var headerPairs = rawHeaders.split('\r\n');
	for (var i = headerPairs.length; i--; )
	{
		var headerPair = headerPairs[i];
		var index = headerPair.indexOf(': ');
		if (index > 0)
		{
			var key = headerPair.substring(0, index);
			var value = headerPair.substring(index + 2);

			headers = A3($elm$core$Dict$update, key, function(oldValue) {
				return $elm$core$Maybe$Just($elm$core$Maybe$isJust(oldValue)
					? value + ', ' + oldValue.a
					: value
				);
			}, headers);
		}
	}
	return headers;
}


// EXPECT

var _Http_expect = F3(function(type, toBody, toValue)
{
	return {
		$: 0,
		d: type,
		b: toBody,
		a: toValue
	};
});

var _Http_mapExpect = F2(function(func, expect)
{
	return {
		$: 0,
		d: expect.d,
		b: expect.b,
		a: function(x) { return func(expect.a(x)); }
	};
});

function _Http_toDataView(arrayBuffer)
{
	return new DataView(arrayBuffer);
}


// BODY and PARTS

var _Http_emptyBody = { $: 0 };
var _Http_pair = F2(function(a, b) { return { $: 0, a: a, b: b }; });

function _Http_toFormData(parts)
{
	for (var formData = new FormData(); parts.b; parts = parts.b) // WHILE_CONS
	{
		var part = parts.a;
		formData.append(part.a, part.b);
	}
	return formData;
}

var _Http_bytesToBlob = F2(function(mime, bytes)
{
	return new Blob([bytes], { type: mime });
});


// PROGRESS

function _Http_track(router, xhr, tracker)
{
	// TODO check out lengthComputable on loadstart event

	xhr.upload.addEventListener('progress', function(event) {
		if (xhr.c) { return; }
		_Scheduler_rawSpawn(A2($elm$core$Platform$sendToSelf, router, _Utils_Tuple2(tracker, $elm$http$Http$Sending({
			d9: event.loaded,
			dz: event.total
		}))));
	});
	xhr.addEventListener('progress', function(event) {
		if (xhr.c) { return; }
		_Scheduler_rawSpawn(A2($elm$core$Platform$sendToSelf, router, _Utils_Tuple2(tracker, $elm$http$Http$Receiving({
			d6: event.loaded,
			dz: event.lengthComputable ? $elm$core$Maybe$Just(event.total) : $elm$core$Maybe$Nothing
		}))));
	});
}


function _Time_now(millisToPosix)
{
	return _Scheduler_binding(function(callback)
	{
		callback(_Scheduler_succeed(millisToPosix(Date.now())));
	});
}

var _Time_setInterval = F2(function(interval, task)
{
	return _Scheduler_binding(function(callback)
	{
		var id = setInterval(function() { _Scheduler_rawSpawn(task); }, interval);
		return function() { clearInterval(id); };
	});
});

function _Time_here()
{
	return _Scheduler_binding(function(callback)
	{
		callback(_Scheduler_succeed(
			A2($elm$time$Time$customZone, -(new Date().getTimezoneOffset()), _List_Nil)
		));
	});
}


function _Time_getZoneName()
{
	return _Scheduler_binding(function(callback)
	{
		try
		{
			var name = $elm$time$Time$Name(Intl.DateTimeFormat().resolvedOptions().timeZone);
		}
		catch (e)
		{
			var name = $elm$time$Time$Offset(new Date().getTimezoneOffset());
		}
		callback(_Scheduler_succeed(name));
	});
}


function _Url_percentEncode(string)
{
	return encodeURIComponent(string);
}

function _Url_percentDecode(string)
{
	try
	{
		return $elm$core$Maybe$Just(decodeURIComponent(string));
	}
	catch (e)
	{
		return $elm$core$Maybe$Nothing;
	}
}var $elm$core$Basics$EQ = 1;
var $elm$core$Basics$GT = 2;
var $elm$core$Basics$LT = 0;
var $elm$core$List$cons = _List_cons;
var $elm$core$Dict$foldr = F3(
	function (func, acc, t) {
		foldr:
		while (true) {
			if (t.$ === -2) {
				return acc;
			} else {
				var key = t.b;
				var value = t.c;
				var left = t.d;
				var right = t.e;
				var $temp$func = func,
					$temp$acc = A3(
					func,
					key,
					value,
					A3($elm$core$Dict$foldr, func, acc, right)),
					$temp$t = left;
				func = $temp$func;
				acc = $temp$acc;
				t = $temp$t;
				continue foldr;
			}
		}
	});
var $elm$core$Dict$toList = function (dict) {
	return A3(
		$elm$core$Dict$foldr,
		F3(
			function (key, value, list) {
				return A2(
					$elm$core$List$cons,
					_Utils_Tuple2(key, value),
					list);
			}),
		_List_Nil,
		dict);
};
var $elm$core$Dict$keys = function (dict) {
	return A3(
		$elm$core$Dict$foldr,
		F3(
			function (key, value, keyList) {
				return A2($elm$core$List$cons, key, keyList);
			}),
		_List_Nil,
		dict);
};
var $elm$core$Set$toList = function (_v0) {
	var dict = _v0;
	return $elm$core$Dict$keys(dict);
};
var $elm$core$Elm$JsArray$foldr = _JsArray_foldr;
var $elm$core$Array$foldr = F3(
	function (func, baseCase, _v0) {
		var tree = _v0.c;
		var tail = _v0.d;
		var helper = F2(
			function (node, acc) {
				if (!node.$) {
					var subTree = node.a;
					return A3($elm$core$Elm$JsArray$foldr, helper, acc, subTree);
				} else {
					var values = node.a;
					return A3($elm$core$Elm$JsArray$foldr, func, acc, values);
				}
			});
		return A3(
			$elm$core$Elm$JsArray$foldr,
			helper,
			A3($elm$core$Elm$JsArray$foldr, func, baseCase, tail),
			tree);
	});
var $elm$core$Array$toList = function (array) {
	return A3($elm$core$Array$foldr, $elm$core$List$cons, _List_Nil, array);
};
var $elm$core$Result$Err = function (a) {
	return {$: 1, a: a};
};
var $elm$json$Json$Decode$Failure = F2(
	function (a, b) {
		return {$: 3, a: a, b: b};
	});
var $elm$json$Json$Decode$Field = F2(
	function (a, b) {
		return {$: 0, a: a, b: b};
	});
var $elm$json$Json$Decode$Index = F2(
	function (a, b) {
		return {$: 1, a: a, b: b};
	});
var $elm$core$Result$Ok = function (a) {
	return {$: 0, a: a};
};
var $elm$json$Json$Decode$OneOf = function (a) {
	return {$: 2, a: a};
};
var $elm$core$Basics$False = 1;
var $elm$core$Basics$add = _Basics_add;
var $elm$core$Maybe$Just = function (a) {
	return {$: 0, a: a};
};
var $elm$core$Maybe$Nothing = {$: 1};
var $elm$core$String$all = _String_all;
var $elm$core$Basics$and = _Basics_and;
var $elm$core$Basics$append = _Utils_append;
var $elm$json$Json$Encode$encode = _Json_encode;
var $elm$core$String$fromInt = _String_fromNumber;
var $elm$core$String$join = F2(
	function (sep, chunks) {
		return A2(
			_String_join,
			sep,
			_List_toArray(chunks));
	});
var $elm$core$String$split = F2(
	function (sep, string) {
		return _List_fromArray(
			A2(_String_split, sep, string));
	});
var $elm$json$Json$Decode$indent = function (str) {
	return A2(
		$elm$core$String$join,
		'\u000A    ',
		A2($elm$core$String$split, '\u000A', str));
};
var $elm$core$List$foldl = F3(
	function (func, acc, list) {
		foldl:
		while (true) {
			if (!list.b) {
				return acc;
			} else {
				var x = list.a;
				var xs = list.b;
				var $temp$func = func,
					$temp$acc = A2(func, x, acc),
					$temp$list = xs;
				func = $temp$func;
				acc = $temp$acc;
				list = $temp$list;
				continue foldl;
			}
		}
	});
var $elm$core$List$length = function (xs) {
	return A3(
		$elm$core$List$foldl,
		F2(
			function (_v0, i) {
				return i + 1;
			}),
		0,
		xs);
};
var $elm$core$List$map2 = _List_map2;
var $elm$core$Basics$le = _Utils_le;
var $elm$core$Basics$sub = _Basics_sub;
var $elm$core$List$rangeHelp = F3(
	function (lo, hi, list) {
		rangeHelp:
		while (true) {
			if (_Utils_cmp(lo, hi) < 1) {
				var $temp$lo = lo,
					$temp$hi = hi - 1,
					$temp$list = A2($elm$core$List$cons, hi, list);
				lo = $temp$lo;
				hi = $temp$hi;
				list = $temp$list;
				continue rangeHelp;
			} else {
				return list;
			}
		}
	});
var $elm$core$List$range = F2(
	function (lo, hi) {
		return A3($elm$core$List$rangeHelp, lo, hi, _List_Nil);
	});
var $elm$core$List$indexedMap = F2(
	function (f, xs) {
		return A3(
			$elm$core$List$map2,
			f,
			A2(
				$elm$core$List$range,
				0,
				$elm$core$List$length(xs) - 1),
			xs);
	});
var $elm$core$Char$toCode = _Char_toCode;
var $elm$core$Char$isLower = function (_char) {
	var code = $elm$core$Char$toCode(_char);
	return (97 <= code) && (code <= 122);
};
var $elm$core$Char$isUpper = function (_char) {
	var code = $elm$core$Char$toCode(_char);
	return (code <= 90) && (65 <= code);
};
var $elm$core$Basics$or = _Basics_or;
var $elm$core$Char$isAlpha = function (_char) {
	return $elm$core$Char$isLower(_char) || $elm$core$Char$isUpper(_char);
};
var $elm$core$Char$isDigit = function (_char) {
	var code = $elm$core$Char$toCode(_char);
	return (code <= 57) && (48 <= code);
};
var $elm$core$Char$isAlphaNum = function (_char) {
	return $elm$core$Char$isLower(_char) || ($elm$core$Char$isUpper(_char) || $elm$core$Char$isDigit(_char));
};
var $elm$core$List$reverse = function (list) {
	return A3($elm$core$List$foldl, $elm$core$List$cons, _List_Nil, list);
};
var $elm$core$String$uncons = _String_uncons;
var $elm$json$Json$Decode$errorOneOf = F2(
	function (i, error) {
		return '\u000A\u000A(' + ($elm$core$String$fromInt(i + 1) + (') ' + $elm$json$Json$Decode$indent(
			$elm$json$Json$Decode$errorToString(error))));
	});
var $elm$json$Json$Decode$errorToString = function (error) {
	return A2($elm$json$Json$Decode$errorToStringHelp, error, _List_Nil);
};
var $elm$json$Json$Decode$errorToStringHelp = F2(
	function (error, context) {
		errorToStringHelp:
		while (true) {
			switch (error.$) {
				case 0:
					var f = error.a;
					var err = error.b;
					var isSimple = function () {
						var _v1 = $elm$core$String$uncons(f);
						if (_v1.$ === 1) {
							return false;
						} else {
							var _v2 = _v1.a;
							var _char = _v2.a;
							var rest = _v2.b;
							return $elm$core$Char$isAlpha(_char) && A2($elm$core$String$all, $elm$core$Char$isAlphaNum, rest);
						}
					}();
					var fieldName = isSimple ? ('.' + f) : ('[\u0027' + (f + '\u0027]'));
					var $temp$error = err,
						$temp$context = A2($elm$core$List$cons, fieldName, context);
					error = $temp$error;
					context = $temp$context;
					continue errorToStringHelp;
				case 1:
					var i = error.a;
					var err = error.b;
					var indexName = '[' + ($elm$core$String$fromInt(i) + ']');
					var $temp$error = err,
						$temp$context = A2($elm$core$List$cons, indexName, context);
					error = $temp$error;
					context = $temp$context;
					continue errorToStringHelp;
				case 2:
					var errors = error.a;
					if (!errors.b) {
						return 'Ran into a Json.Decode.oneOf with no possibilities' + function () {
							if (!context.b) {
								return '!';
							} else {
								return ' at json' + A2(
									$elm$core$String$join,
									'',
									$elm$core$List$reverse(context));
							}
						}();
					} else {
						if (!errors.b.b) {
							var err = errors.a;
							var $temp$error = err,
								$temp$context = context;
							error = $temp$error;
							context = $temp$context;
							continue errorToStringHelp;
						} else {
							var starter = function () {
								if (!context.b) {
									return 'Json.Decode.oneOf';
								} else {
									return 'The Json.Decode.oneOf at json' + A2(
										$elm$core$String$join,
										'',
										$elm$core$List$reverse(context));
								}
							}();
							var introduction = starter + (' failed in the following ' + ($elm$core$String$fromInt(
								$elm$core$List$length(errors)) + ' ways:'));
							return A2(
								$elm$core$String$join,
								'\u000A\u000A',
								A2(
									$elm$core$List$cons,
									introduction,
									A2($elm$core$List$indexedMap, $elm$json$Json$Decode$errorOneOf, errors)));
						}
					}
				default:
					var msg = error.a;
					var json = error.b;
					var introduction = function () {
						if (!context.b) {
							return 'Problem with the given value:\u000A\u000A';
						} else {
							return 'Problem with the value at json' + (A2(
								$elm$core$String$join,
								'',
								$elm$core$List$reverse(context)) + ':\u000A\u000A    ');
						}
					}();
					return introduction + ($elm$json$Json$Decode$indent(
						A2($elm$json$Json$Encode$encode, 4, json)) + ('\u000A\u000A' + msg));
			}
		}
	});
var $elm$core$Array$branchFactor = 32;
var $elm$core$Array$Array_elm_builtin = F4(
	function (a, b, c, d) {
		return {$: 0, a: a, b: b, c: c, d: d};
	});
var $elm$core$Elm$JsArray$empty = _JsArray_empty;
var $elm$core$Basics$ceiling = _Basics_ceiling;
var $elm$core$Basics$fdiv = _Basics_fdiv;
var $elm$core$Basics$logBase = F2(
	function (base, number) {
		return _Basics_log(number) / _Basics_log(base);
	});
var $elm$core$Basics$toFloat = _Basics_toFloat;
var $elm$core$Array$shiftStep = $elm$core$Basics$ceiling(
	A2($elm$core$Basics$logBase, 2, $elm$core$Array$branchFactor));
var $elm$core$Array$empty = A4($elm$core$Array$Array_elm_builtin, 0, $elm$core$Array$shiftStep, $elm$core$Elm$JsArray$empty, $elm$core$Elm$JsArray$empty);
var $elm$core$Elm$JsArray$initialize = _JsArray_initialize;
var $elm$core$Array$Leaf = function (a) {
	return {$: 1, a: a};
};
var $elm$core$Basics$apL = F2(
	function (f, x) {
		return f(x);
	});
var $elm$core$Basics$apR = F2(
	function (x, f) {
		return f(x);
	});
var $elm$core$Basics$eq = _Utils_equal;
var $elm$core$Basics$floor = _Basics_floor;
var $elm$core$Elm$JsArray$length = _JsArray_length;
var $elm$core$Basics$gt = _Utils_gt;
var $elm$core$Basics$max = F2(
	function (x, y) {
		return (_Utils_cmp(x, y) > 0) ? x : y;
	});
var $elm$core$Basics$mul = _Basics_mul;
var $elm$core$Array$SubTree = function (a) {
	return {$: 0, a: a};
};
var $elm$core$Elm$JsArray$initializeFromList = _JsArray_initializeFromList;
var $elm$core$Array$compressNodes = F2(
	function (nodes, acc) {
		compressNodes:
		while (true) {
			var _v0 = A2($elm$core$Elm$JsArray$initializeFromList, $elm$core$Array$branchFactor, nodes);
			var node = _v0.a;
			var remainingNodes = _v0.b;
			var newAcc = A2(
				$elm$core$List$cons,
				$elm$core$Array$SubTree(node),
				acc);
			if (!remainingNodes.b) {
				return $elm$core$List$reverse(newAcc);
			} else {
				var $temp$nodes = remainingNodes,
					$temp$acc = newAcc;
				nodes = $temp$nodes;
				acc = $temp$acc;
				continue compressNodes;
			}
		}
	});
var $elm$core$Tuple$first = function (_v0) {
	var x = _v0.a;
	return x;
};
var $elm$core$Array$treeFromBuilder = F2(
	function (nodeList, nodeListSize) {
		treeFromBuilder:
		while (true) {
			var newNodeSize = $elm$core$Basics$ceiling(nodeListSize / $elm$core$Array$branchFactor);
			if (newNodeSize === 1) {
				return A2($elm$core$Elm$JsArray$initializeFromList, $elm$core$Array$branchFactor, nodeList).a;
			} else {
				var $temp$nodeList = A2($elm$core$Array$compressNodes, nodeList, _List_Nil),
					$temp$nodeListSize = newNodeSize;
				nodeList = $temp$nodeList;
				nodeListSize = $temp$nodeListSize;
				continue treeFromBuilder;
			}
		}
	});
var $elm$core$Array$builderToArray = F2(
	function (reverseNodeList, builder) {
		if (!builder.l) {
			return A4(
				$elm$core$Array$Array_elm_builtin,
				$elm$core$Elm$JsArray$length(builder.q),
				$elm$core$Array$shiftStep,
				$elm$core$Elm$JsArray$empty,
				builder.q);
		} else {
			var treeLen = builder.l * $elm$core$Array$branchFactor;
			var depth = $elm$core$Basics$floor(
				A2($elm$core$Basics$logBase, $elm$core$Array$branchFactor, treeLen - 1));
			var correctNodeList = reverseNodeList ? $elm$core$List$reverse(builder.t) : builder.t;
			var tree = A2($elm$core$Array$treeFromBuilder, correctNodeList, builder.l);
			return A4(
				$elm$core$Array$Array_elm_builtin,
				$elm$core$Elm$JsArray$length(builder.q) + treeLen,
				A2($elm$core$Basics$max, 5, depth * $elm$core$Array$shiftStep),
				tree,
				builder.q);
		}
	});
var $elm$core$Basics$idiv = _Basics_idiv;
var $elm$core$Basics$lt = _Utils_lt;
var $elm$core$Array$initializeHelp = F5(
	function (fn, fromIndex, len, nodeList, tail) {
		initializeHelp:
		while (true) {
			if (fromIndex < 0) {
				return A2(
					$elm$core$Array$builderToArray,
					false,
					{t: nodeList, l: (len / $elm$core$Array$branchFactor) | 0, q: tail});
			} else {
				var leaf = $elm$core$Array$Leaf(
					A3($elm$core$Elm$JsArray$initialize, $elm$core$Array$branchFactor, fromIndex, fn));
				var $temp$fn = fn,
					$temp$fromIndex = fromIndex - $elm$core$Array$branchFactor,
					$temp$len = len,
					$temp$nodeList = A2($elm$core$List$cons, leaf, nodeList),
					$temp$tail = tail;
				fn = $temp$fn;
				fromIndex = $temp$fromIndex;
				len = $temp$len;
				nodeList = $temp$nodeList;
				tail = $temp$tail;
				continue initializeHelp;
			}
		}
	});
var $elm$core$Basics$remainderBy = _Basics_remainderBy;
var $elm$core$Array$initialize = F2(
	function (len, fn) {
		if (len <= 0) {
			return $elm$core$Array$empty;
		} else {
			var tailLen = len % $elm$core$Array$branchFactor;
			var tail = A3($elm$core$Elm$JsArray$initialize, tailLen, len - tailLen, fn);
			var initialFromIndex = (len - tailLen) - $elm$core$Array$branchFactor;
			return A5($elm$core$Array$initializeHelp, fn, initialFromIndex, len, _List_Nil, tail);
		}
	});
var $elm$core$Basics$True = 0;
var $elm$core$Result$isOk = function (result) {
	if (!result.$) {
		return true;
	} else {
		return false;
	}
};
var $elm$json$Json$Decode$map = _Json_map1;
var $elm$json$Json$Decode$map2 = _Json_map2;
var $elm$json$Json$Decode$succeed = _Json_succeed;
var $elm$virtual_dom$VirtualDom$toHandlerInt = function (handler) {
	switch (handler.$) {
		case 0:
			return 0;
		case 1:
			return 1;
		case 2:
			return 2;
		default:
			return 3;
	}
};
var $elm$browser$Browser$External = function (a) {
	return {$: 1, a: a};
};
var $elm$browser$Browser$Internal = function (a) {
	return {$: 0, a: a};
};
var $elm$core$Basics$identity = function (x) {
	return x;
};
var $elm$browser$Browser$Dom$NotFound = $elm$core$Basics$identity;
var $elm$url$Url$Http = 0;
var $elm$url$Url$Https = 1;
var $elm$url$Url$Url = F6(
	function (protocol, host, port_, path, query, fragment) {
		return {cR: fragment, cX: host, dd: path, di: port_, dl: protocol, dm: query};
	});
var $elm$core$String$contains = _String_contains;
var $elm$core$String$length = _String_length;
var $elm$core$String$slice = _String_slice;
var $elm$core$String$dropLeft = F2(
	function (n, string) {
		return (n < 1) ? string : A3(
			$elm$core$String$slice,
			n,
			$elm$core$String$length(string),
			string);
	});
var $elm$core$String$indexes = _String_indexes;
var $elm$core$String$isEmpty = function (string) {
	return string === '';
};
var $elm$core$String$left = F2(
	function (n, string) {
		return (n < 1) ? '' : A3($elm$core$String$slice, 0, n, string);
	});
var $elm$core$String$toInt = _String_toInt;
var $elm$url$Url$chompBeforePath = F5(
	function (protocol, path, params, frag, str) {
		if ($elm$core$String$isEmpty(str) || A2($elm$core$String$contains, '@', str)) {
			return $elm$core$Maybe$Nothing;
		} else {
			var _v0 = A2($elm$core$String$indexes, ':', str);
			if (!_v0.b) {
				return $elm$core$Maybe$Just(
					A6($elm$url$Url$Url, protocol, str, $elm$core$Maybe$Nothing, path, params, frag));
			} else {
				if (!_v0.b.b) {
					var i = _v0.a;
					var _v1 = $elm$core$String$toInt(
						A2($elm$core$String$dropLeft, i + 1, str));
					if (_v1.$ === 1) {
						return $elm$core$Maybe$Nothing;
					} else {
						var port_ = _v1;
						return $elm$core$Maybe$Just(
							A6(
								$elm$url$Url$Url,
								protocol,
								A2($elm$core$String$left, i, str),
								port_,
								path,
								params,
								frag));
					}
				} else {
					return $elm$core$Maybe$Nothing;
				}
			}
		}
	});
var $elm$url$Url$chompBeforeQuery = F4(
	function (protocol, params, frag, str) {
		if ($elm$core$String$isEmpty(str)) {
			return $elm$core$Maybe$Nothing;
		} else {
			var _v0 = A2($elm$core$String$indexes, '/', str);
			if (!_v0.b) {
				return A5($elm$url$Url$chompBeforePath, protocol, '/', params, frag, str);
			} else {
				var i = _v0.a;
				return A5(
					$elm$url$Url$chompBeforePath,
					protocol,
					A2($elm$core$String$dropLeft, i, str),
					params,
					frag,
					A2($elm$core$String$left, i, str));
			}
		}
	});
var $elm$url$Url$chompBeforeFragment = F3(
	function (protocol, frag, str) {
		if ($elm$core$String$isEmpty(str)) {
			return $elm$core$Maybe$Nothing;
		} else {
			var _v0 = A2($elm$core$String$indexes, '?', str);
			if (!_v0.b) {
				return A4($elm$url$Url$chompBeforeQuery, protocol, $elm$core$Maybe$Nothing, frag, str);
			} else {
				var i = _v0.a;
				return A4(
					$elm$url$Url$chompBeforeQuery,
					protocol,
					$elm$core$Maybe$Just(
						A2($elm$core$String$dropLeft, i + 1, str)),
					frag,
					A2($elm$core$String$left, i, str));
			}
		}
	});
var $elm$url$Url$chompAfterProtocol = F2(
	function (protocol, str) {
		if ($elm$core$String$isEmpty(str)) {
			return $elm$core$Maybe$Nothing;
		} else {
			var _v0 = A2($elm$core$String$indexes, '#', str);
			if (!_v0.b) {
				return A3($elm$url$Url$chompBeforeFragment, protocol, $elm$core$Maybe$Nothing, str);
			} else {
				var i = _v0.a;
				return A3(
					$elm$url$Url$chompBeforeFragment,
					protocol,
					$elm$core$Maybe$Just(
						A2($elm$core$String$dropLeft, i + 1, str)),
					A2($elm$core$String$left, i, str));
			}
		}
	});
var $elm$core$String$startsWith = _String_startsWith;
var $elm$url$Url$fromString = function (str) {
	return A2($elm$core$String$startsWith, 'http://', str) ? A2(
		$elm$url$Url$chompAfterProtocol,
		0,
		A2($elm$core$String$dropLeft, 7, str)) : (A2($elm$core$String$startsWith, 'https://', str) ? A2(
		$elm$url$Url$chompAfterProtocol,
		1,
		A2($elm$core$String$dropLeft, 8, str)) : $elm$core$Maybe$Nothing);
};
var $elm$core$Basics$never = function (_v0) {
	never:
	while (true) {
		var nvr = _v0;
		var $temp$_v0 = nvr;
		_v0 = $temp$_v0;
		continue never;
	}
};
var $elm$core$Task$Perform = $elm$core$Basics$identity;
var $elm$core$Task$succeed = _Scheduler_succeed;
var $elm$core$Task$init = $elm$core$Task$succeed(0);
var $elm$core$List$foldrHelper = F4(
	function (fn, acc, ctr, ls) {
		if (!ls.b) {
			return acc;
		} else {
			var a = ls.a;
			var r1 = ls.b;
			if (!r1.b) {
				return A2(fn, a, acc);
			} else {
				var b = r1.a;
				var r2 = r1.b;
				if (!r2.b) {
					return A2(
						fn,
						a,
						A2(fn, b, acc));
				} else {
					var c = r2.a;
					var r3 = r2.b;
					if (!r3.b) {
						return A2(
							fn,
							a,
							A2(
								fn,
								b,
								A2(fn, c, acc)));
					} else {
						var d = r3.a;
						var r4 = r3.b;
						var res = (ctr > 500) ? A3(
							$elm$core$List$foldl,
							fn,
							acc,
							$elm$core$List$reverse(r4)) : A4($elm$core$List$foldrHelper, fn, acc, ctr + 1, r4);
						return A2(
							fn,
							a,
							A2(
								fn,
								b,
								A2(
									fn,
									c,
									A2(fn, d, res))));
					}
				}
			}
		}
	});
var $elm$core$List$foldr = F3(
	function (fn, acc, ls) {
		return A4($elm$core$List$foldrHelper, fn, acc, 0, ls);
	});
var $elm$core$List$map = F2(
	function (f, xs) {
		return A3(
			$elm$core$List$foldr,
			F2(
				function (x, acc) {
					return A2(
						$elm$core$List$cons,
						f(x),
						acc);
				}),
			_List_Nil,
			xs);
	});
var $elm$core$Task$andThen = _Scheduler_andThen;
var $elm$core$Task$map = F2(
	function (func, taskA) {
		return A2(
			$elm$core$Task$andThen,
			function (a) {
				return $elm$core$Task$succeed(
					func(a));
			},
			taskA);
	});
var $elm$core$Task$map2 = F3(
	function (func, taskA, taskB) {
		return A2(
			$elm$core$Task$andThen,
			function (a) {
				return A2(
					$elm$core$Task$andThen,
					function (b) {
						return $elm$core$Task$succeed(
							A2(func, a, b));
					},
					taskB);
			},
			taskA);
	});
var $elm$core$Task$sequence = function (tasks) {
	return A3(
		$elm$core$List$foldr,
		$elm$core$Task$map2($elm$core$List$cons),
		$elm$core$Task$succeed(_List_Nil),
		tasks);
};
var $elm$core$Platform$sendToApp = _Platform_sendToApp;
var $elm$core$Task$spawnCmd = F2(
	function (router, _v0) {
		var task = _v0;
		return _Scheduler_spawn(
			A2(
				$elm$core$Task$andThen,
				$elm$core$Platform$sendToApp(router),
				task));
	});
var $elm$core$Task$onEffects = F3(
	function (router, commands, state) {
		return A2(
			$elm$core$Task$map,
			function (_v0) {
				return 0;
			},
			$elm$core$Task$sequence(
				A2(
					$elm$core$List$map,
					$elm$core$Task$spawnCmd(router),
					commands)));
	});
var $elm$core$Task$onSelfMsg = F3(
	function (_v0, _v1, _v2) {
		return $elm$core$Task$succeed(0);
	});
var $elm$core$Task$cmdMap = F2(
	function (tagger, _v0) {
		var task = _v0;
		return A2($elm$core$Task$map, tagger, task);
	});
_Platform_effectManagers['Task'] = _Platform_createManager($elm$core$Task$init, $elm$core$Task$onEffects, $elm$core$Task$onSelfMsg, $elm$core$Task$cmdMap);
var $elm$core$Task$command = _Platform_leaf('Task');
var $elm$core$Task$perform = F2(
	function (toMessage, task) {
		return $elm$core$Task$command(
			A2($elm$core$Task$map, toMessage, task));
	});
var $elm$browser$Browser$element = _Browser_element;
var $author$project$Main$Loading = {$: 1};
var $author$project$Main$NotAsked = {$: 0};
var $author$project$Main$OverviewTab = 0;
var $author$project$Main$SyncAll = 1;
var $elm$core$Dict$RBEmpty_elm_builtin = {$: -2};
var $elm$core$Dict$empty = $elm$core$Dict$RBEmpty_elm_builtin;
var $author$project$Main$GotStatus = F2(
	function (a, b) {
		return {$: 7, a: a, b: b};
	});
var $author$project$Main$BadUrlError = function (a) {
	return {$: 4, a: a};
};
var $author$project$Main$DecodeError = function (a) {
	return {$: 3, a: a};
};
var $author$project$Main$HttpError = F2(
	function (a, b) {
		return {$: 0, a: a, b: b};
	});
var $author$project$Main$NetworkError = function (a) {
	return {$: 1, a: a};
};
var $author$project$Main$TimeoutError = {$: 2};
var $elm$core$Maybe$andThen = F2(
	function (callback, maybeValue) {
		if (!maybeValue.$) {
			var value = maybeValue.a;
			return callback(value);
		} else {
			return $elm$core$Maybe$Nothing;
		}
	});
var $elm$json$Json$Decode$decodeString = _Json_runOnString;
var $elm$http$Http$BadStatus_ = F2(
	function (a, b) {
		return {$: 3, a: a, b: b};
	});
var $elm$http$Http$BadUrl_ = function (a) {
	return {$: 0, a: a};
};
var $elm$http$Http$GoodStatus_ = F2(
	function (a, b) {
		return {$: 4, a: a, b: b};
	});
var $elm$http$Http$NetworkError_ = {$: 2};
var $elm$http$Http$Receiving = function (a) {
	return {$: 1, a: a};
};
var $elm$http$Http$Sending = function (a) {
	return {$: 0, a: a};
};
var $elm$http$Http$Timeout_ = {$: 1};
var $elm$core$Maybe$isJust = function (maybe) {
	if (!maybe.$) {
		return true;
	} else {
		return false;
	}
};
var $elm$core$Platform$sendToSelf = _Platform_sendToSelf;
var $elm$core$Basics$compare = _Utils_compare;
var $elm$core$Dict$get = F2(
	function (targetKey, dict) {
		get:
		while (true) {
			if (dict.$ === -2) {
				return $elm$core$Maybe$Nothing;
			} else {
				var key = dict.b;
				var value = dict.c;
				var left = dict.d;
				var right = dict.e;
				var _v1 = A2($elm$core$Basics$compare, targetKey, key);
				switch (_v1) {
					case 0:
						var $temp$targetKey = targetKey,
							$temp$dict = left;
						targetKey = $temp$targetKey;
						dict = $temp$dict;
						continue get;
					case 1:
						return $elm$core$Maybe$Just(value);
					default:
						var $temp$targetKey = targetKey,
							$temp$dict = right;
						targetKey = $temp$targetKey;
						dict = $temp$dict;
						continue get;
				}
			}
		}
	});
var $elm$core$Dict$Black = 1;
var $elm$core$Dict$RBNode_elm_builtin = F5(
	function (a, b, c, d, e) {
		return {$: -1, a: a, b: b, c: c, d: d, e: e};
	});
var $elm$core$Dict$Red = 0;
var $elm$core$Dict$balance = F5(
	function (color, key, value, left, right) {
		if ((right.$ === -1) && (!right.a)) {
			var _v1 = right.a;
			var rK = right.b;
			var rV = right.c;
			var rLeft = right.d;
			var rRight = right.e;
			if ((left.$ === -1) && (!left.a)) {
				var _v3 = left.a;
				var lK = left.b;
				var lV = left.c;
				var lLeft = left.d;
				var lRight = left.e;
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					0,
					key,
					value,
					A5($elm$core$Dict$RBNode_elm_builtin, 1, lK, lV, lLeft, lRight),
					A5($elm$core$Dict$RBNode_elm_builtin, 1, rK, rV, rLeft, rRight));
			} else {
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					color,
					rK,
					rV,
					A5($elm$core$Dict$RBNode_elm_builtin, 0, key, value, left, rLeft),
					rRight);
			}
		} else {
			if ((((left.$ === -1) && (!left.a)) && (left.d.$ === -1)) && (!left.d.a)) {
				var _v5 = left.a;
				var lK = left.b;
				var lV = left.c;
				var _v6 = left.d;
				var _v7 = _v6.a;
				var llK = _v6.b;
				var llV = _v6.c;
				var llLeft = _v6.d;
				var llRight = _v6.e;
				var lRight = left.e;
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					0,
					lK,
					lV,
					A5($elm$core$Dict$RBNode_elm_builtin, 1, llK, llV, llLeft, llRight),
					A5($elm$core$Dict$RBNode_elm_builtin, 1, key, value, lRight, right));
			} else {
				return A5($elm$core$Dict$RBNode_elm_builtin, color, key, value, left, right);
			}
		}
	});
var $elm$core$Dict$insertHelp = F3(
	function (key, value, dict) {
		if (dict.$ === -2) {
			return A5($elm$core$Dict$RBNode_elm_builtin, 0, key, value, $elm$core$Dict$RBEmpty_elm_builtin, $elm$core$Dict$RBEmpty_elm_builtin);
		} else {
			var nColor = dict.a;
			var nKey = dict.b;
			var nValue = dict.c;
			var nLeft = dict.d;
			var nRight = dict.e;
			var _v1 = A2($elm$core$Basics$compare, key, nKey);
			switch (_v1) {
				case 0:
					return A5(
						$elm$core$Dict$balance,
						nColor,
						nKey,
						nValue,
						A3($elm$core$Dict$insertHelp, key, value, nLeft),
						nRight);
				case 1:
					return A5($elm$core$Dict$RBNode_elm_builtin, nColor, nKey, value, nLeft, nRight);
				default:
					return A5(
						$elm$core$Dict$balance,
						nColor,
						nKey,
						nValue,
						nLeft,
						A3($elm$core$Dict$insertHelp, key, value, nRight));
			}
		}
	});
var $elm$core$Dict$insert = F3(
	function (key, value, dict) {
		var _v0 = A3($elm$core$Dict$insertHelp, key, value, dict);
		if ((_v0.$ === -1) && (!_v0.a)) {
			var _v1 = _v0.a;
			var k = _v0.b;
			var v = _v0.c;
			var l = _v0.d;
			var r = _v0.e;
			return A5($elm$core$Dict$RBNode_elm_builtin, 1, k, v, l, r);
		} else {
			var x = _v0;
			return x;
		}
	});
var $elm$core$Dict$getMin = function (dict) {
	getMin:
	while (true) {
		if ((dict.$ === -1) && (dict.d.$ === -1)) {
			var left = dict.d;
			var $temp$dict = left;
			dict = $temp$dict;
			continue getMin;
		} else {
			return dict;
		}
	}
};
var $elm$core$Dict$moveRedLeft = function (dict) {
	if (((dict.$ === -1) && (dict.d.$ === -1)) && (dict.e.$ === -1)) {
		if ((dict.e.d.$ === -1) && (!dict.e.d.a)) {
			var clr = dict.a;
			var k = dict.b;
			var v = dict.c;
			var _v1 = dict.d;
			var lClr = _v1.a;
			var lK = _v1.b;
			var lV = _v1.c;
			var lLeft = _v1.d;
			var lRight = _v1.e;
			var _v2 = dict.e;
			var rClr = _v2.a;
			var rK = _v2.b;
			var rV = _v2.c;
			var rLeft = _v2.d;
			var _v3 = rLeft.a;
			var rlK = rLeft.b;
			var rlV = rLeft.c;
			var rlL = rLeft.d;
			var rlR = rLeft.e;
			var rRight = _v2.e;
			return A5(
				$elm$core$Dict$RBNode_elm_builtin,
				0,
				rlK,
				rlV,
				A5(
					$elm$core$Dict$RBNode_elm_builtin,
					1,
					k,
					v,
					A5($elm$core$Dict$RBNode_elm_builtin, 0, lK, lV, lLeft, lRight),
					rlL),
				A5($elm$core$Dict$RBNode_elm_builtin, 1, rK, rV, rlR, rRight));
		} else {
			var clr = dict.a;
			var k = dict.b;
			var v = dict.c;
			var _v4 = dict.d;
			var lClr = _v4.a;
			var lK = _v4.b;
			var lV = _v4.c;
			var lLeft = _v4.d;
			var lRight = _v4.e;
			var _v5 = dict.e;
			var rClr = _v5.a;
			var rK = _v5.b;
			var rV = _v5.c;
			var rLeft = _v5.d;
			var rRight = _v5.e;
			if (clr === 1) {
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					1,
					k,
					v,
					A5($elm$core$Dict$RBNode_elm_builtin, 0, lK, lV, lLeft, lRight),
					A5($elm$core$Dict$RBNode_elm_builtin, 0, rK, rV, rLeft, rRight));
			} else {
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					1,
					k,
					v,
					A5($elm$core$Dict$RBNode_elm_builtin, 0, lK, lV, lLeft, lRight),
					A5($elm$core$Dict$RBNode_elm_builtin, 0, rK, rV, rLeft, rRight));
			}
		}
	} else {
		return dict;
	}
};
var $elm$core$Dict$moveRedRight = function (dict) {
	if (((dict.$ === -1) && (dict.d.$ === -1)) && (dict.e.$ === -1)) {
		if ((dict.d.d.$ === -1) && (!dict.d.d.a)) {
			var clr = dict.a;
			var k = dict.b;
			var v = dict.c;
			var _v1 = dict.d;
			var lClr = _v1.a;
			var lK = _v1.b;
			var lV = _v1.c;
			var _v2 = _v1.d;
			var _v3 = _v2.a;
			var llK = _v2.b;
			var llV = _v2.c;
			var llLeft = _v2.d;
			var llRight = _v2.e;
			var lRight = _v1.e;
			var _v4 = dict.e;
			var rClr = _v4.a;
			var rK = _v4.b;
			var rV = _v4.c;
			var rLeft = _v4.d;
			var rRight = _v4.e;
			return A5(
				$elm$core$Dict$RBNode_elm_builtin,
				0,
				lK,
				lV,
				A5($elm$core$Dict$RBNode_elm_builtin, 1, llK, llV, llLeft, llRight),
				A5(
					$elm$core$Dict$RBNode_elm_builtin,
					1,
					k,
					v,
					lRight,
					A5($elm$core$Dict$RBNode_elm_builtin, 0, rK, rV, rLeft, rRight)));
		} else {
			var clr = dict.a;
			var k = dict.b;
			var v = dict.c;
			var _v5 = dict.d;
			var lClr = _v5.a;
			var lK = _v5.b;
			var lV = _v5.c;
			var lLeft = _v5.d;
			var lRight = _v5.e;
			var _v6 = dict.e;
			var rClr = _v6.a;
			var rK = _v6.b;
			var rV = _v6.c;
			var rLeft = _v6.d;
			var rRight = _v6.e;
			if (clr === 1) {
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					1,
					k,
					v,
					A5($elm$core$Dict$RBNode_elm_builtin, 0, lK, lV, lLeft, lRight),
					A5($elm$core$Dict$RBNode_elm_builtin, 0, rK, rV, rLeft, rRight));
			} else {
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					1,
					k,
					v,
					A5($elm$core$Dict$RBNode_elm_builtin, 0, lK, lV, lLeft, lRight),
					A5($elm$core$Dict$RBNode_elm_builtin, 0, rK, rV, rLeft, rRight));
			}
		}
	} else {
		return dict;
	}
};
var $elm$core$Dict$removeHelpPrepEQGT = F7(
	function (targetKey, dict, color, key, value, left, right) {
		if ((left.$ === -1) && (!left.a)) {
			var _v1 = left.a;
			var lK = left.b;
			var lV = left.c;
			var lLeft = left.d;
			var lRight = left.e;
			return A5(
				$elm$core$Dict$RBNode_elm_builtin,
				color,
				lK,
				lV,
				lLeft,
				A5($elm$core$Dict$RBNode_elm_builtin, 0, key, value, lRight, right));
		} else {
			_v2$2:
			while (true) {
				if ((right.$ === -1) && (right.a === 1)) {
					if (right.d.$ === -1) {
						if (right.d.a === 1) {
							var _v3 = right.a;
							var _v4 = right.d;
							var _v5 = _v4.a;
							return $elm$core$Dict$moveRedRight(dict);
						} else {
							break _v2$2;
						}
					} else {
						var _v6 = right.a;
						var _v7 = right.d;
						return $elm$core$Dict$moveRedRight(dict);
					}
				} else {
					break _v2$2;
				}
			}
			return dict;
		}
	});
var $elm$core$Dict$removeMin = function (dict) {
	if ((dict.$ === -1) && (dict.d.$ === -1)) {
		var color = dict.a;
		var key = dict.b;
		var value = dict.c;
		var left = dict.d;
		var lColor = left.a;
		var lLeft = left.d;
		var right = dict.e;
		if (lColor === 1) {
			if ((lLeft.$ === -1) && (!lLeft.a)) {
				var _v3 = lLeft.a;
				return A5(
					$elm$core$Dict$RBNode_elm_builtin,
					color,
					key,
					value,
					$elm$core$Dict$removeMin(left),
					right);
			} else {
				var _v4 = $elm$core$Dict$moveRedLeft(dict);
				if (_v4.$ === -1) {
					var nColor = _v4.a;
					var nKey = _v4.b;
					var nValue = _v4.c;
					var nLeft = _v4.d;
					var nRight = _v4.e;
					return A5(
						$elm$core$Dict$balance,
						nColor,
						nKey,
						nValue,
						$elm$core$Dict$removeMin(nLeft),
						nRight);
				} else {
					return $elm$core$Dict$RBEmpty_elm_builtin;
				}
			}
		} else {
			return A5(
				$elm$core$Dict$RBNode_elm_builtin,
				color,
				key,
				value,
				$elm$core$Dict$removeMin(left),
				right);
		}
	} else {
		return $elm$core$Dict$RBEmpty_elm_builtin;
	}
};
var $elm$core$Dict$removeHelp = F2(
	function (targetKey, dict) {
		if (dict.$ === -2) {
			return $elm$core$Dict$RBEmpty_elm_builtin;
		} else {
			var color = dict.a;
			var key = dict.b;
			var value = dict.c;
			var left = dict.d;
			var right = dict.e;
			if (_Utils_cmp(targetKey, key) < 0) {
				if ((left.$ === -1) && (left.a === 1)) {
					var _v4 = left.a;
					var lLeft = left.d;
					if ((lLeft.$ === -1) && (!lLeft.a)) {
						var _v6 = lLeft.a;
						return A5(
							$elm$core$Dict$RBNode_elm_builtin,
							color,
							key,
							value,
							A2($elm$core$Dict$removeHelp, targetKey, left),
							right);
					} else {
						var _v7 = $elm$core$Dict$moveRedLeft(dict);
						if (_v7.$ === -1) {
							var nColor = _v7.a;
							var nKey = _v7.b;
							var nValue = _v7.c;
							var nLeft = _v7.d;
							var nRight = _v7.e;
							return A5(
								$elm$core$Dict$balance,
								nColor,
								nKey,
								nValue,
								A2($elm$core$Dict$removeHelp, targetKey, nLeft),
								nRight);
						} else {
							return $elm$core$Dict$RBEmpty_elm_builtin;
						}
					}
				} else {
					return A5(
						$elm$core$Dict$RBNode_elm_builtin,
						color,
						key,
						value,
						A2($elm$core$Dict$removeHelp, targetKey, left),
						right);
				}
			} else {
				return A2(
					$elm$core$Dict$removeHelpEQGT,
					targetKey,
					A7($elm$core$Dict$removeHelpPrepEQGT, targetKey, dict, color, key, value, left, right));
			}
		}
	});
var $elm$core$Dict$removeHelpEQGT = F2(
	function (targetKey, dict) {
		if (dict.$ === -1) {
			var color = dict.a;
			var key = dict.b;
			var value = dict.c;
			var left = dict.d;
			var right = dict.e;
			if (_Utils_eq(targetKey, key)) {
				var _v1 = $elm$core$Dict$getMin(right);
				if (_v1.$ === -1) {
					var minKey = _v1.b;
					var minValue = _v1.c;
					return A5(
						$elm$core$Dict$balance,
						color,
						minKey,
						minValue,
						left,
						$elm$core$Dict$removeMin(right));
				} else {
					return $elm$core$Dict$RBEmpty_elm_builtin;
				}
			} else {
				return A5(
					$elm$core$Dict$balance,
					color,
					key,
					value,
					left,
					A2($elm$core$Dict$removeHelp, targetKey, right));
			}
		} else {
			return $elm$core$Dict$RBEmpty_elm_builtin;
		}
	});
var $elm$core$Dict$remove = F2(
	function (key, dict) {
		var _v0 = A2($elm$core$Dict$removeHelp, key, dict);
		if ((_v0.$ === -1) && (!_v0.a)) {
			var _v1 = _v0.a;
			var k = _v0.b;
			var v = _v0.c;
			var l = _v0.d;
			var r = _v0.e;
			return A5($elm$core$Dict$RBNode_elm_builtin, 1, k, v, l, r);
		} else {
			var x = _v0;
			return x;
		}
	});
var $elm$core$Dict$update = F3(
	function (targetKey, alter, dictionary) {
		var _v0 = alter(
			A2($elm$core$Dict$get, targetKey, dictionary));
		if (!_v0.$) {
			var value = _v0.a;
			return A3($elm$core$Dict$insert, targetKey, value, dictionary);
		} else {
			return A2($elm$core$Dict$remove, targetKey, dictionary);
		}
	});
var $elm$core$Basics$composeR = F3(
	function (f, g, x) {
		return g(
			f(x));
	});
var $elm$http$Http$expectStringResponse = F2(
	function (toMsg, toResult) {
		return A3(
			_Http_expect,
			'',
			$elm$core$Basics$identity,
			A2($elm$core$Basics$composeR, toResult, toMsg));
	});
var $elm$json$Json$Decode$field = _Json_decodeField;
var $elm$json$Json$Decode$string = _Json_decodeString;
var $elm$core$Result$toMaybe = function (result) {
	if (!result.$) {
		var v = result.a;
		return $elm$core$Maybe$Just(v);
	} else {
		return $elm$core$Maybe$Nothing;
	}
};
var $elm$core$String$trim = _String_trim;
var $elm$core$Maybe$withDefault = F2(
	function (_default, maybe) {
		if (!maybe.$) {
			var value = maybe.a;
			return value;
		} else {
			return _default;
		}
	});
var $author$project$Main$expectJsonWithError = F2(
	function (toMsg, decoder) {
		return A2(
			$elm$http$Http$expectStringResponse,
			toMsg,
			function (response) {
				switch (response.$) {
					case 0:
						var url = response.a;
						return $elm$core$Result$Err(
							$author$project$Main$BadUrlError(url));
					case 1:
						return $elm$core$Result$Err($author$project$Main$TimeoutError);
					case 2:
						return $elm$core$Result$Err(
							$author$project$Main$NetworkError('Network error — check connection to HEAD controller.'));
					case 3:
						var metadata = response.a;
						var body = response.b;
						var extracted = A2(
							$elm$core$Maybe$withDefault,
							$elm$core$String$isEmpty(
								$elm$core$String$trim(body)) ? metadata.eb : $elm$core$String$trim(body),
							A2(
								$elm$core$Maybe$andThen,
								function (s) {
									return $elm$core$String$isEmpty(
										$elm$core$String$trim(s)) ? $elm$core$Maybe$Nothing : $elm$core$Maybe$Just(
										$elm$core$String$trim(s));
								},
								$elm$core$Result$toMaybe(
									A2(
										$elm$json$Json$Decode$decodeString,
										A2($elm$json$Json$Decode$field, 'error', $elm$json$Json$Decode$string),
										body))));
						return $elm$core$Result$Err(
							A2($author$project$Main$HttpError, metadata.ea, extracted));
					default:
						var body = response.b;
						var _v1 = A2($elm$json$Json$Decode$decodeString, decoder, body);
						if (!_v1.$) {
							var val = _v1.a;
							return $elm$core$Result$Ok(val);
						} else {
							var err = _v1.a;
							return $elm$core$Result$Err(
								$author$project$Main$DecodeError(
									$elm$json$Json$Decode$errorToString(err)));
						}
				}
			});
	});
var $elm$http$Http$emptyBody = _Http_emptyBody;
var $elm$http$Http$Request = function (a) {
	return {$: 1, a: a};
};
var $elm$http$Http$State = F2(
	function (reqs, subs) {
		return {dq: reqs, dA: subs};
	});
var $elm$http$Http$init = $elm$core$Task$succeed(
	A2($elm$http$Http$State, $elm$core$Dict$empty, _List_Nil));
var $elm$core$Process$kill = _Scheduler_kill;
var $elm$core$Process$spawn = _Scheduler_spawn;
var $elm$http$Http$updateReqs = F3(
	function (router, cmds, reqs) {
		updateReqs:
		while (true) {
			if (!cmds.b) {
				return $elm$core$Task$succeed(reqs);
			} else {
				var cmd = cmds.a;
				var otherCmds = cmds.b;
				if (!cmd.$) {
					var tracker = cmd.a;
					var _v2 = A2($elm$core$Dict$get, tracker, reqs);
					if (_v2.$ === 1) {
						var $temp$router = router,
							$temp$cmds = otherCmds,
							$temp$reqs = reqs;
						router = $temp$router;
						cmds = $temp$cmds;
						reqs = $temp$reqs;
						continue updateReqs;
					} else {
						var pid = _v2.a;
						return A2(
							$elm$core$Task$andThen,
							function (_v3) {
								return A3(
									$elm$http$Http$updateReqs,
									router,
									otherCmds,
									A2($elm$core$Dict$remove, tracker, reqs));
							},
							$elm$core$Process$kill(pid));
					}
				} else {
					var req = cmd.a;
					return A2(
						$elm$core$Task$andThen,
						function (pid) {
							var _v4 = req.dF;
							if (_v4.$ === 1) {
								return A3($elm$http$Http$updateReqs, router, otherCmds, reqs);
							} else {
								var tracker = _v4.a;
								return A3(
									$elm$http$Http$updateReqs,
									router,
									otherCmds,
									A3($elm$core$Dict$insert, tracker, pid, reqs));
							}
						},
						$elm$core$Process$spawn(
							A3(
								_Http_toTask,
								router,
								$elm$core$Platform$sendToApp(router),
								req)));
				}
			}
		}
	});
var $elm$http$Http$onEffects = F4(
	function (router, cmds, subs, state) {
		return A2(
			$elm$core$Task$andThen,
			function (reqs) {
				return $elm$core$Task$succeed(
					A2($elm$http$Http$State, reqs, subs));
			},
			A3($elm$http$Http$updateReqs, router, cmds, state.dq));
	});
var $elm$core$List$maybeCons = F3(
	function (f, mx, xs) {
		var _v0 = f(mx);
		if (!_v0.$) {
			var x = _v0.a;
			return A2($elm$core$List$cons, x, xs);
		} else {
			return xs;
		}
	});
var $elm$core$List$filterMap = F2(
	function (f, xs) {
		return A3(
			$elm$core$List$foldr,
			$elm$core$List$maybeCons(f),
			_List_Nil,
			xs);
	});
var $elm$http$Http$maybeSend = F4(
	function (router, desiredTracker, progress, _v0) {
		var actualTracker = _v0.a;
		var toMsg = _v0.b;
		return _Utils_eq(desiredTracker, actualTracker) ? $elm$core$Maybe$Just(
			A2(
				$elm$core$Platform$sendToApp,
				router,
				toMsg(progress))) : $elm$core$Maybe$Nothing;
	});
var $elm$http$Http$onSelfMsg = F3(
	function (router, _v0, state) {
		var tracker = _v0.a;
		var progress = _v0.b;
		return A2(
			$elm$core$Task$andThen,
			function (_v1) {
				return $elm$core$Task$succeed(state);
			},
			$elm$core$Task$sequence(
				A2(
					$elm$core$List$filterMap,
					A3($elm$http$Http$maybeSend, router, tracker, progress),
					state.dA)));
	});
var $elm$http$Http$Cancel = function (a) {
	return {$: 0, a: a};
};
var $elm$http$Http$cmdMap = F2(
	function (func, cmd) {
		if (!cmd.$) {
			var tracker = cmd.a;
			return $elm$http$Http$Cancel(tracker);
		} else {
			var r = cmd.a;
			return $elm$http$Http$Request(
				{
					dP: r.dP,
					j: r.j,
					f: A2(_Http_mapExpect, func, r.f),
					cV: r.cV,
					d$: r.d$,
					ed: r.ed,
					dF: r.dF,
					h: r.h
				});
		}
	});
var $elm$http$Http$MySub = F2(
	function (a, b) {
		return {$: 0, a: a, b: b};
	});
var $elm$http$Http$subMap = F2(
	function (func, _v0) {
		var tracker = _v0.a;
		var toMsg = _v0.b;
		return A2(
			$elm$http$Http$MySub,
			tracker,
			A2($elm$core$Basics$composeR, toMsg, func));
	});
_Platform_effectManagers['Http'] = _Platform_createManager($elm$http$Http$init, $elm$http$Http$onEffects, $elm$http$Http$onSelfMsg, $elm$http$Http$cmdMap, $elm$http$Http$subMap);
var $elm$http$Http$command = _Platform_leaf('Http');
var $elm$http$Http$subscription = _Platform_leaf('Http');
var $elm$http$Http$request = function (r) {
	return $elm$http$Http$command(
		$elm$http$Http$Request(
			{dP: false, j: r.j, f: r.f, cV: r.cV, d$: r.d$, ed: r.ed, dF: r.dF, h: r.h}));
};
var $elm$http$Http$get = function (r) {
	return $elm$http$Http$request(
		{j: $elm$http$Http$emptyBody, f: r.f, cV: _List_Nil, d$: 'GET', ed: $elm$core$Maybe$Nothing, dF: $elm$core$Maybe$Nothing, h: r.h});
};
var $author$project$Main$StatusSnapshot = F4(
	function (siteId, generation, connectedWires, sites) {
		return {a4: connectedWires, r: generation, bz: siteId, cf: sites};
	});
var $elm$json$Json$Decode$andThen = _Json_andThen;
var $elm$json$Json$Decode$decodeValue = _Json_run;
var $elm$json$Json$Decode$fail = _Json_fail;
var $elm$json$Json$Decode$oneOf = _Json_oneOf;
var $elm$json$Json$Decode$maybe = function (decoder) {
	return $elm$json$Json$Decode$oneOf(
		_List_fromArray(
			[
				A2($elm$json$Json$Decode$map, $elm$core$Maybe$Just, decoder),
				$elm$json$Json$Decode$succeed($elm$core$Maybe$Nothing)
			]));
};
var $elm$json$Json$Decode$null = _Json_decodeNull;
var $elm$json$Json$Decode$nullable = function (decoder) {
	return $elm$json$Json$Decode$oneOf(
		_List_fromArray(
			[
				$elm$json$Json$Decode$null($elm$core$Maybe$Nothing),
				A2($elm$json$Json$Decode$map, $elm$core$Maybe$Just, decoder)
			]));
};
var $elm$json$Json$Decode$value = _Json_decodeValue;
var $author$project$Main$optionalField = F2(
	function (fieldName, innerDecoder) {
		return A2(
			$elm$json$Json$Decode$andThen,
			function (mVal) {
				if (mVal.$ === 1) {
					return $elm$json$Json$Decode$succeed($elm$core$Maybe$Nothing);
				} else {
					var val = mVal.a;
					var _v1 = A2(
						$elm$json$Json$Decode$decodeValue,
						$elm$json$Json$Decode$nullable(innerDecoder),
						val);
					if (!_v1.$) {
						var res = _v1.a;
						return $elm$json$Json$Decode$succeed(res);
					} else {
						var err = _v1.a;
						return $elm$json$Json$Decode$fail(
							'field ' + (fieldName + (': ' + $elm$json$Json$Decode$errorToString(err))));
					}
				}
			},
			$elm$json$Json$Decode$maybe(
				A2($elm$json$Json$Decode$field, fieldName, $elm$json$Json$Decode$value)));
	});
var $author$project$Main$defaultField = F3(
	function (fieldName, fallback, innerDecoder) {
		return A2(
			$elm$json$Json$Decode$map,
			$elm$core$Maybe$withDefault(fallback),
			A2($author$project$Main$optionalField, fieldName, innerDecoder));
	});
var $elm$json$Json$Decode$int = _Json_decodeInt;
var $elm$json$Json$Decode$list = _Json_decodeList;
var $elm$json$Json$Decode$map4 = _Json_map4;
var $author$project$Main$SiteStatus = F6(
	function (siteId, name, lanCidr, apSsid, tailscaleConfig, wires) {
		return {aL: apSsid, aR: lanCidr, d: name, bz: siteId, ck: tailscaleConfig, F: wires};
	});
var $elm$json$Json$Decode$map6 = _Json_map6;
var $author$project$Main$TailscaleConfigSummary = F7(
	function (enabled, advertiseExitNode, acceptRoutes, ssh, hasAuthKey, advertiseRoutes, tailnetDomain) {
		return {ah: acceptRoutes, cq: advertiseExitNode, cr: advertiseRoutes, e: enabled, cU: hasAuthKey, at: ssh, dC: tailnetDomain};
	});
var $elm$json$Json$Decode$bool = _Json_decodeBool;
var $elm$json$Json$Decode$map7 = _Json_map7;
var $author$project$Main$tailscaleConfigDecoder = A8(
	$elm$json$Json$Decode$map7,
	$author$project$Main$TailscaleConfigSummary,
	A3($author$project$Main$defaultField, 'enabled', false, $elm$json$Json$Decode$bool),
	A3($author$project$Main$defaultField, 'advertise_exit_node', false, $elm$json$Json$Decode$bool),
	A3($author$project$Main$defaultField, 'accept_routes', true, $elm$json$Json$Decode$bool),
	A3($author$project$Main$defaultField, 'ssh', false, $elm$json$Json$Decode$bool),
	A3($author$project$Main$defaultField, 'has_auth_key', false, $elm$json$Json$Decode$bool),
	A3(
		$author$project$Main$defaultField,
		'advertise_routes',
		_List_Nil,
		$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
	A2($author$project$Main$optionalField, 'tailnet_domain', $elm$json$Json$Decode$string));
var $author$project$Main$WireStatus = F7(
	function (wireId, name, connected, board, wanPort, wifiSta, cellular) {
		return {bm: board, cD: cellular, aM: connected, d: name, ag: wanPort, dJ: wifiSta, c: wireId};
	});
var $author$project$Main$CellularStatus = F5(
	function (name, device, apn, mtu, metric) {
		return {ay: apn, aa: device, ap: metric, aE: mtu, d: name};
	});
var $elm$json$Json$Decode$map5 = _Json_map5;
var $author$project$Main$cellularDecoder = A6(
	$elm$json$Json$Decode$map5,
	$author$project$Main$CellularStatus,
	A2($elm$json$Json$Decode$field, 'name', $elm$json$Json$Decode$string),
	A2($elm$json$Json$Decode$field, 'device', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'apn', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'mtu', $elm$json$Json$Decode$int),
	A2($author$project$Main$optionalField, 'metric', $elm$json$Json$Decode$int));
var $author$project$Main$WifiStaStatus = F8(
	function (name, device, ssid, bssid, security, untrusted, captivePortal, metric) {
		return {T: bssid, al: captivePortal, aa: device, ap: metric, d: name, g: security, C: ssid, aI: untrusted};
	});
var $elm$json$Json$Decode$map8 = _Json_map8;
var $author$project$Main$wifiStaDecoder = A9(
	$elm$json$Json$Decode$map8,
	$author$project$Main$WifiStaStatus,
	A2($elm$json$Json$Decode$field, 'name', $elm$json$Json$Decode$string),
	A2($elm$json$Json$Decode$field, 'device', $elm$json$Json$Decode$string),
	A2($elm$json$Json$Decode$field, 'ssid', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'bssid', $elm$json$Json$Decode$string),
	A2($elm$json$Json$Decode$field, 'security', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'untrusted', false, $elm$json$Json$Decode$bool),
	A3($author$project$Main$defaultField, 'captive_portal', false, $elm$json$Json$Decode$bool),
	A2($author$project$Main$optionalField, 'metric', $elm$json$Json$Decode$int));
var $author$project$Main$wireStatusDecoder = A8(
	$elm$json$Json$Decode$map7,
	$author$project$Main$WireStatus,
	A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'name', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'connected', false, $elm$json$Json$Decode$bool),
	A2($author$project$Main$optionalField, 'board', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'wan_port', $elm$json$Json$Decode$string),
	A3(
		$author$project$Main$defaultField,
		'wifi_sta',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$wifiStaDecoder)),
	A2($author$project$Main$optionalField, 'cellular', $author$project$Main$cellularDecoder));
var $author$project$Main$siteStatusDecoder = A7(
	$elm$json$Json$Decode$map6,
	$author$project$Main$SiteStatus,
	A2($elm$json$Json$Decode$field, 'site_id', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'name', '', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'lan_cidr', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'ap_ssid', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'tailscale_config', $author$project$Main$tailscaleConfigDecoder),
	A3(
		$author$project$Main$defaultField,
		'wires',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$wireStatusDecoder)));
var $author$project$Main$statusDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$StatusSnapshot,
	A2($elm$json$Json$Decode$field, 'site_id', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'generation', $elm$json$Json$Decode$int),
	A3(
		$author$project$Main$defaultField,
		'connected_wires',
		_List_Nil,
		$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
	A3(
		$author$project$Main$defaultField,
		'sites',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$siteStatusDecoder)));
var $author$project$Main$fetchStatus = function (syncMode) {
	return $elm$http$Http$get(
		{
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotStatus(syncMode),
				$author$project$Main$statusDecoder),
			h: '/api/status'
		});
};
var $author$project$Main$initialAddMemberForm = {aQ: '', aS: '', L: '', aV: '', aW: ''};
var $author$project$Main$initialCellularForm = {ay: '', aa: '', e: false, ap: '', aE: ''};
var $author$project$Main$initialJoinForm = {Y: '5g', T: '', al: false, o: '', g: 'sae-mixed', bQ: '', C: '', aI: true};
var $author$project$Main$initialSetupForm = {a0: '', bk: 'sae-mixed', aL: '', bn: '', bo: '', bq: 'US', aR: '', bx: '', bA: '', bb: true, bc: '', bD: '', P: false, bd: false, be: false, ag: ''};
var $author$project$Main$initialTailscaleForm = {ah: true, ai: '', Z: false, a5: '', e: false, aN: false, at: false};
var $author$project$Main$initialUpgradeForm = {bl: '', bw: '', au: ''};
var $author$project$Main$init = function (_v0) {
	return _Utils_Tuple2(
		{R: 0, S: 0, ax: $author$project$Main$initialAddMemberForm, u: $author$project$Main$NotAsked, G: $elm$core$Maybe$Nothing, ak: $author$project$Main$NotAsked, am: $author$project$Main$initialCellularForm, x: $author$project$Main$NotAsked, U: $elm$core$Maybe$Nothing, H: $elm$core$Maybe$Nothing, _: $elm$core$Maybe$Nothing, an: $elm$core$Maybe$Nothing, k: false, m: $author$project$Main$NotAsked, b: $elm$core$Maybe$Nothing, bK: false, a: 1, ao: $author$project$Main$NotAsked, K: $author$project$Main$initialJoinForm, aD: $elm$core$Dict$empty, a7: $elm$core$Dict$empty, W: $elm$core$Maybe$Nothing, i: $author$project$Main$NotAsked, ba: '', ad: $author$project$Main$NotAsked, bP: $elm$core$Maybe$Nothing, p: '', aH: $author$project$Main$initialSetupForm, N: false, ae: $author$project$Main$Loading, O: $author$project$Main$NotAsked, X: $author$project$Main$initialTailscaleForm, av: $author$project$Main$NotAsked, aK: $author$project$Main$initialUpgradeForm, E: $author$project$Main$NotAsked},
		$author$project$Main$fetchStatus(1));
};
var $author$project$Main$PollUpgrades = function (a) {
	return {$: 124, a: a};
};
var $elm$time$Time$Every = F2(
	function (a, b) {
		return {$: 0, a: a, b: b};
	});
var $elm$time$Time$State = F2(
	function (taggers, processes) {
		return {dk: processes, dB: taggers};
	});
var $elm$time$Time$init = $elm$core$Task$succeed(
	A2($elm$time$Time$State, $elm$core$Dict$empty, $elm$core$Dict$empty));
var $elm$time$Time$addMySub = F2(
	function (_v0, state) {
		var interval = _v0.a;
		var tagger = _v0.b;
		var _v1 = A2($elm$core$Dict$get, interval, state);
		if (_v1.$ === 1) {
			return A3(
				$elm$core$Dict$insert,
				interval,
				_List_fromArray(
					[tagger]),
				state);
		} else {
			var taggers = _v1.a;
			return A3(
				$elm$core$Dict$insert,
				interval,
				A2($elm$core$List$cons, tagger, taggers),
				state);
		}
	});
var $elm$core$Dict$foldl = F3(
	function (func, acc, dict) {
		foldl:
		while (true) {
			if (dict.$ === -2) {
				return acc;
			} else {
				var key = dict.b;
				var value = dict.c;
				var left = dict.d;
				var right = dict.e;
				var $temp$func = func,
					$temp$acc = A3(
					func,
					key,
					value,
					A3($elm$core$Dict$foldl, func, acc, left)),
					$temp$dict = right;
				func = $temp$func;
				acc = $temp$acc;
				dict = $temp$dict;
				continue foldl;
			}
		}
	});
var $elm$core$Dict$merge = F6(
	function (leftStep, bothStep, rightStep, leftDict, rightDict, initialResult) {
		var stepState = F3(
			function (rKey, rValue, _v0) {
				stepState:
				while (true) {
					var list = _v0.a;
					var result = _v0.b;
					if (!list.b) {
						return _Utils_Tuple2(
							list,
							A3(rightStep, rKey, rValue, result));
					} else {
						var _v2 = list.a;
						var lKey = _v2.a;
						var lValue = _v2.b;
						var rest = list.b;
						if (_Utils_cmp(lKey, rKey) < 0) {
							var $temp$rKey = rKey,
								$temp$rValue = rValue,
								$temp$_v0 = _Utils_Tuple2(
								rest,
								A3(leftStep, lKey, lValue, result));
							rKey = $temp$rKey;
							rValue = $temp$rValue;
							_v0 = $temp$_v0;
							continue stepState;
						} else {
							if (_Utils_cmp(lKey, rKey) > 0) {
								return _Utils_Tuple2(
									list,
									A3(rightStep, rKey, rValue, result));
							} else {
								return _Utils_Tuple2(
									rest,
									A4(bothStep, lKey, lValue, rValue, result));
							}
						}
					}
				}
			});
		var _v3 = A3(
			$elm$core$Dict$foldl,
			stepState,
			_Utils_Tuple2(
				$elm$core$Dict$toList(leftDict),
				initialResult),
			rightDict);
		var leftovers = _v3.a;
		var intermediateResult = _v3.b;
		return A3(
			$elm$core$List$foldl,
			F2(
				function (_v4, result) {
					var k = _v4.a;
					var v = _v4.b;
					return A3(leftStep, k, v, result);
				}),
			intermediateResult,
			leftovers);
	});
var $elm$time$Time$Name = function (a) {
	return {$: 0, a: a};
};
var $elm$time$Time$Offset = function (a) {
	return {$: 1, a: a};
};
var $elm$time$Time$Zone = F2(
	function (a, b) {
		return {$: 0, a: a, b: b};
	});
var $elm$time$Time$customZone = $elm$time$Time$Zone;
var $elm$time$Time$setInterval = _Time_setInterval;
var $elm$time$Time$spawnHelp = F3(
	function (router, intervals, processes) {
		if (!intervals.b) {
			return $elm$core$Task$succeed(processes);
		} else {
			var interval = intervals.a;
			var rest = intervals.b;
			var spawnTimer = $elm$core$Process$spawn(
				A2(
					$elm$time$Time$setInterval,
					interval,
					A2($elm$core$Platform$sendToSelf, router, interval)));
			var spawnRest = function (id) {
				return A3(
					$elm$time$Time$spawnHelp,
					router,
					rest,
					A3($elm$core$Dict$insert, interval, id, processes));
			};
			return A2($elm$core$Task$andThen, spawnRest, spawnTimer);
		}
	});
var $elm$time$Time$onEffects = F3(
	function (router, subs, _v0) {
		var processes = _v0.dk;
		var rightStep = F3(
			function (_v6, id, _v7) {
				var spawns = _v7.a;
				var existing = _v7.b;
				var kills = _v7.c;
				return _Utils_Tuple3(
					spawns,
					existing,
					A2(
						$elm$core$Task$andThen,
						function (_v5) {
							return kills;
						},
						$elm$core$Process$kill(id)));
			});
		var newTaggers = A3($elm$core$List$foldl, $elm$time$Time$addMySub, $elm$core$Dict$empty, subs);
		var leftStep = F3(
			function (interval, taggers, _v4) {
				var spawns = _v4.a;
				var existing = _v4.b;
				var kills = _v4.c;
				return _Utils_Tuple3(
					A2($elm$core$List$cons, interval, spawns),
					existing,
					kills);
			});
		var bothStep = F4(
			function (interval, taggers, id, _v3) {
				var spawns = _v3.a;
				var existing = _v3.b;
				var kills = _v3.c;
				return _Utils_Tuple3(
					spawns,
					A3($elm$core$Dict$insert, interval, id, existing),
					kills);
			});
		var _v1 = A6(
			$elm$core$Dict$merge,
			leftStep,
			bothStep,
			rightStep,
			newTaggers,
			processes,
			_Utils_Tuple3(
				_List_Nil,
				$elm$core$Dict$empty,
				$elm$core$Task$succeed(0)));
		var spawnList = _v1.a;
		var existingDict = _v1.b;
		var killTask = _v1.c;
		return A2(
			$elm$core$Task$andThen,
			function (newProcesses) {
				return $elm$core$Task$succeed(
					A2($elm$time$Time$State, newTaggers, newProcesses));
			},
			A2(
				$elm$core$Task$andThen,
				function (_v2) {
					return A3($elm$time$Time$spawnHelp, router, spawnList, existingDict);
				},
				killTask));
	});
var $elm$time$Time$Posix = $elm$core$Basics$identity;
var $elm$time$Time$millisToPosix = $elm$core$Basics$identity;
var $elm$time$Time$now = _Time_now($elm$time$Time$millisToPosix);
var $elm$time$Time$onSelfMsg = F3(
	function (router, interval, state) {
		var _v0 = A2($elm$core$Dict$get, interval, state.dB);
		if (_v0.$ === 1) {
			return $elm$core$Task$succeed(state);
		} else {
			var taggers = _v0.a;
			var tellTaggers = function (time) {
				return $elm$core$Task$sequence(
					A2(
						$elm$core$List$map,
						function (tagger) {
							return A2(
								$elm$core$Platform$sendToApp,
								router,
								tagger(time));
						},
						taggers));
			};
			return A2(
				$elm$core$Task$andThen,
				function (_v1) {
					return $elm$core$Task$succeed(state);
				},
				A2($elm$core$Task$andThen, tellTaggers, $elm$time$Time$now));
		}
	});
var $elm$core$Basics$composeL = F3(
	function (g, f, x) {
		return g(
			f(x));
	});
var $elm$time$Time$subMap = F2(
	function (f, _v0) {
		var interval = _v0.a;
		var tagger = _v0.b;
		return A2(
			$elm$time$Time$Every,
			interval,
			A2($elm$core$Basics$composeL, f, tagger));
	});
_Platform_effectManagers['Time'] = _Platform_createManager($elm$time$Time$init, $elm$time$Time$onEffects, $elm$time$Time$onSelfMsg, 0, $elm$time$Time$subMap);
var $elm$time$Time$subscription = _Platform_leaf('Time');
var $elm$time$Time$every = F2(
	function (interval, tagger) {
		return $elm$time$Time$subscription(
			A2($elm$time$Time$Every, interval, tagger));
	});
var $elm$core$List$any = F2(
	function (isOkay, list) {
		any:
		while (true) {
			if (!list.b) {
				return false;
			} else {
				var x = list.a;
				var xs = list.b;
				if (isOkay(x)) {
					return true;
				} else {
					var $temp$isOkay = isOkay,
						$temp$list = xs;
					isOkay = $temp$isOkay;
					list = $temp$list;
					continue any;
				}
			}
		}
	});
var $elm$core$List$member = F2(
	function (x, xs) {
		return A2(
			$elm$core$List$any,
			function (a) {
				return _Utils_eq(a, x);
			},
			xs);
	});
var $elm$core$Basics$not = _Basics_not;
var $elm$core$String$toLower = _String_toLower;
var $author$project$Main$isRunActive = function (run) {
	return !A2(
		$elm$core$List$member,
		$elm$core$String$toLower(run.aY),
		_List_fromArray(
			['completed', 'succeeded', 'failed', 'aborted', 'rolled_back']));
};
var $author$project$Main$hasActiveUpgrade = function (state) {
	if (state.$ === 2) {
		var runs = state.a;
		return A2($elm$core$List$any, $author$project$Main$isRunActive, runs);
	} else {
		return false;
	}
};
var $elm$core$Platform$Sub$batch = _Platform_batch;
var $elm$core$Platform$Sub$none = $elm$core$Platform$Sub$batch(_List_Nil);
var $author$project$Main$upgradePollIntervalMs = 3000;
var $author$project$Main$subscriptions = function (model) {
	return $author$project$Main$hasActiveUpgrade(model.E) ? A2($elm$time$Time$every, $author$project$Main$upgradePollIntervalMs, $author$project$Main$PollUpgrades) : $elm$core$Platform$Sub$none;
};
var $author$project$Main$Failed = function (a) {
	return {$: 3, a: a};
};
var $author$project$Main$Feedback = F2(
	function (kind, message) {
		return {y: kind, a8: message};
	});
var $author$project$Main$FeedbackErr = 1;
var $author$project$Main$FeedbackInfo = 2;
var $author$project$Main$FeedbackOk = 0;
var $author$project$Main$GotApproveWireResult = F2(
	function (a, b) {
		return {$: 107, a: a, b: b};
	});
var $author$project$Main$GotRevokeWireResult = F2(
	function (a, b) {
		return {$: 111, a: a, b: b};
	});
var $author$project$Main$GotUpgrades = function (a) {
	return {$: 14, a: a};
};
var $author$project$Main$GotUpgradesPoll = function (a) {
	return {$: 15, a: a};
};
var $author$project$Main$HealthTab = 5;
var $author$project$Main$Loaded = function (a) {
	return {$: 2, a: a};
};
var $author$project$Main$SyncCellular = 3;
var $author$project$Main$SyncNone = 0;
var $author$project$Main$SyncTailscale = 2;
var $elm$core$Platform$Cmd$batch = _Platform_batch;
var $author$project$Main$decInFlight = function (model) {
	return _Utils_update(
		model,
		{
			a: A2($elm$core$Basics$max, 0, model.a - 1)
		});
};
var $author$project$Main$normalizeNetworkKind = function (raw) {
	var _v0 = $elm$core$String$toLower(
		$elm$core$String$trim(raw));
	switch (_v0) {
		case 'iot':
			return 'iot';
		case 'guest':
			return 'guest';
		default:
			return 'main';
	}
};
var $author$project$Main$defaultPolicyForKind = function (raw) {
	var _v0 = $author$project$Main$normalizeNetworkKind(raw);
	switch (_v0) {
		case 'iot':
			return {v: true, n: true, s: false, w: true};
		case 'guest':
			return {v: false, n: true, s: true, w: false};
		default:
			return {v: false, n: true, s: false, w: false};
	}
};
var $author$project$Main$GotAlerts = F2(
	function (a, b) {
		return {$: 16, a: a, b: b};
	});
var $author$project$Main$AlertItem = F7(
	function (id, at, wireId, severity, kind, message, acked) {
		return {bi: acked, a1: at, c_: id, y: kind, a8: message, ce: severity, c: wireId};
	});
var $author$project$Main$alertDecoder = A8(
	$elm$json$Json$Decode$map7,
	$author$project$Main$AlertItem,
	A2($elm$json$Json$Decode$field, 'id', $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'at', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'wire_id', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'severity', 'info', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'kind', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'message', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'acked', false, $elm$json$Json$Decode$bool));
var $author$project$Main$fetchAlerts = function (includeAll) {
	var qs = includeAll ? '?all=true' : '';
	return $elm$http$Http$get(
		{
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotAlerts(includeAll),
				A2(
					$elm$json$Json$Decode$field,
					'alerts',
					$elm$json$Json$Decode$list($author$project$Main$alertDecoder))),
			h: '/api/alerts' + qs
		});
};
var $author$project$Main$GotBackhaul = function (a) {
	return {$: 12, a: a};
};
var $author$project$Main$BackhaulStatus = F4(
	function (dppCsign, meshing, wires, dppRelayEvents) {
		return {bW: dppCsign, bX: dppRelayEvents, bN: meshing, F: wires};
	});
var $elm$core$Dict$fromList = function (assocs) {
	return A3(
		$elm$core$List$foldl,
		F2(
			function (_v0, dict) {
				var key = _v0.a;
				var value = _v0.b;
				return A3($elm$core$Dict$insert, key, value, dict);
			}),
		$elm$core$Dict$empty,
		assocs);
};
var $elm$json$Json$Decode$keyValuePairs = _Json_decodeKeyValuePairs;
var $elm$json$Json$Decode$dict = function (decoder) {
	return A2(
		$elm$json$Json$Decode$map,
		$elm$core$Dict$fromList,
		$elm$json$Json$Decode$keyValuePairs(decoder));
};
var $author$project$Main$DppRelayEvent = F3(
	function (at, wireId, frame) {
		return {a1: at, bt: frame, c: wireId};
	});
var $author$project$Main$DppRelayFrame = F4(
	function (enrolleeMac, freqMhz, frameType, bootstrapMethod) {
		return {cA: bootstrapMethod, cN: enrolleeMac, cS: frameType, bL: freqMhz};
	});
var $author$project$Main$dppRelayFrameDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$DppRelayFrame,
	A3($author$project$Main$defaultField, 'enrollee_mac', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'freq_mhz', 0, $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'frame_type', 0, $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'bootstrap_method', '', $elm$json$Json$Decode$string));
var $elm$json$Json$Decode$map3 = _Json_map3;
var $author$project$Main$dppRelayEventDecoder = A4(
	$elm$json$Json$Decode$map3,
	$author$project$Main$DppRelayEvent,
	A3($author$project$Main$defaultField, 'at', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'wire_id', '', $elm$json$Json$Decode$string),
	A2($elm$json$Json$Decode$field, 'frame', $author$project$Main$dppRelayFrameDecoder));
var $author$project$Main$WireBackhaulLive = F6(
	function (parentWireId, phyRateMbps, channel, freqMhz, mode, peersCount) {
		return {a3: channel, bL: freqMhz, d0: mode, dc: parentWireId, de: peersCount, df: phyRateMbps};
	});
var $author$project$Main$andMap = $elm$json$Json$Decode$map2($elm$core$Basics$apR);
var $elm$core$Result$withDefault = F2(
	function (def, result) {
		if (!result.$) {
			var a = result.a;
			return a;
		} else {
			return def;
		}
	});
var $author$project$Main$wireBackhaulLiveDecoder = function () {
	var incumbentParent = A2(
		$elm$json$Json$Decode$andThen,
		function (mv) {
			if (mv.$ === 1) {
				return $elm$json$Json$Decode$succeed(
					_Utils_Tuple2($elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing));
			} else {
				var v = mv.a;
				var wid = A2(
					$elm$core$Result$withDefault,
					$elm$core$Maybe$Nothing,
					A2(
						$elm$json$Json$Decode$decodeValue,
						A2($author$project$Main$optionalField, 'wire_id', $elm$json$Json$Decode$string),
						v));
				var rate = A2(
					$elm$core$Result$withDefault,
					$elm$core$Maybe$Nothing,
					A2(
						$elm$json$Json$Decode$decodeValue,
						A2($author$project$Main$optionalField, 'phy_rate_mbps', $elm$json$Json$Decode$int),
						v));
				return $elm$json$Json$Decode$succeed(
					_Utils_Tuple2(wid, rate));
			}
		},
		$elm$json$Json$Decode$maybe(
			A2($elm$json$Json$Decode$field, 'incumbent_parent', $elm$json$Json$Decode$value)));
	return A2(
		$elm$json$Json$Decode$andThen,
		function (_v0) {
			var pWid = _v0.a;
			var pRate = _v0.b;
			return A2(
				$author$project$Main$andMap,
				$elm$json$Json$Decode$oneOf(
					_List_fromArray(
						[
							A2(
							$elm$json$Json$Decode$map,
							A2($elm$core$Basics$composeR, $elm$core$List$length, $elm$core$Maybe$Just),
							A2(
								$elm$json$Json$Decode$field,
								'peers',
								$elm$json$Json$Decode$list($elm$json$Json$Decode$value))),
							A2(
							$elm$json$Json$Decode$map,
							$elm$core$Maybe$Just,
							A2($elm$json$Json$Decode$field, 'peers_count', $elm$json$Json$Decode$int)),
							$elm$json$Json$Decode$succeed($elm$core$Maybe$Nothing)
						])),
				A2(
					$author$project$Main$andMap,
					A2($author$project$Main$optionalField, 'mode', $elm$json$Json$Decode$string),
					A2(
						$author$project$Main$andMap,
						A2($author$project$Main$optionalField, 'freq_mhz', $elm$json$Json$Decode$int),
						A2(
							$author$project$Main$andMap,
							A2($author$project$Main$optionalField, 'channel', $elm$json$Json$Decode$int),
							A2(
								$author$project$Main$andMap,
								function () {
									if (!pRate.$) {
										return $elm$json$Json$Decode$succeed(pRate);
									} else {
										return A2($author$project$Main$optionalField, 'backhaul_phy_rate_mbps', $elm$json$Json$Decode$int);
									}
								}(),
								$elm$json$Json$Decode$succeed(
									$author$project$Main$WireBackhaulLive(pWid)))))));
		},
		incumbentParent);
}();
var $author$project$Main$backhaulStatusDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$BackhaulStatus,
	A3($author$project$Main$defaultField, 'dpp_csign', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'meshing', false, $elm$json$Json$Decode$bool),
	A3(
		$author$project$Main$defaultField,
		'wires',
		$elm$core$Dict$empty,
		$elm$json$Json$Decode$dict($author$project$Main$wireBackhaulLiveDecoder)),
	A3(
		$author$project$Main$defaultField,
		'dpp_relay_events',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$dppRelayEventDecoder)));
var $author$project$Main$fetchBackhaul = $elm$http$Http$get(
	{
		f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotBackhaul, $author$project$Main$backhaulStatusDecoder),
		h: '/api/backhaul'
	});
var $author$project$Main$GotCluster = function (a) {
	return {$: 18, a: a};
};
var $author$project$Main$AutoHaStatus = F4(
	function (approvedWires, targetVoters, caughtUpLearners, maxVoters) {
		return {cu: approvedWires, cC: caughtUpLearners, c5: maxVoters, cl: targetVoters};
	});
var $author$project$Main$ClusterStatus = function (enabled) {
	return function (clustered) {
		return function (isLeader) {
			return function (role) {
				return function (nodeId) {
					return function (leaderId) {
						return function (leaderHttpAddr) {
							return function (currentTerm) {
								return function (lastApplied) {
									return function (voters) {
										return function (learners) {
											return function (nodes) {
												return function (autoHa) {
													return {a2: autoHa, bp: clustered, cJ: currentTerm, e: enabled, b_: isLeader, c1: lastApplied, c3: leaderHttpAddr, b1: leaderId, bM: learners, L: nodeId, b3: nodes, bO: role, bh: voters};
												};
											};
										};
									};
								};
							};
						};
					};
				};
			};
		};
	};
};
var $author$project$Main$autoHaDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$AutoHaStatus,
	A3($author$project$Main$defaultField, 'approved_wires', 0, $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'target_voters', 3, $elm$json$Json$Decode$int),
	A3(
		$author$project$Main$defaultField,
		'caught_up_learners',
		_List_Nil,
		$elm$json$Json$Decode$list($elm$json$Json$Decode$int)),
	A3($author$project$Main$defaultField, 'max_voters', 7, $elm$json$Json$Decode$int));
var $author$project$Main$HeadNodeMeta = F5(
	function (raftAddr, httpAddr, mgmtEndpoint, pubkeyHex, headId) {
		return {aP: headId, aQ: httpAddr, aS: mgmtEndpoint, cb: pubkeyHex, aW: raftAddr};
	});
var $author$project$Main$headNodeMetaDecoder = A6(
	$elm$json$Json$Decode$map5,
	$author$project$Main$HeadNodeMeta,
	A3($author$project$Main$defaultField, 'raft_addr', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'http_addr', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'mgmt_endpoint', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'pubkey_hex', '', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'head_id', $elm$json$Json$Decode$string));
var $author$project$Main$clusterStatusDecoder = A2(
	$author$project$Main$andMap,
	A3(
		$author$project$Main$defaultField,
		'auto_ha',
		A4($author$project$Main$AutoHaStatus, 0, 3, _List_Nil, 7),
		$author$project$Main$autoHaDecoder),
	A2(
		$author$project$Main$andMap,
		A3(
			$author$project$Main$defaultField,
			'nodes',
			$elm$core$Dict$empty,
			$elm$json$Json$Decode$dict($author$project$Main$headNodeMetaDecoder)),
		A2(
			$author$project$Main$andMap,
			A3(
				$author$project$Main$defaultField,
				'learners',
				_List_Nil,
				$elm$json$Json$Decode$list($elm$json$Json$Decode$int)),
			A2(
				$author$project$Main$andMap,
				A3(
					$author$project$Main$defaultField,
					'voters',
					_List_Nil,
					$elm$json$Json$Decode$list($elm$json$Json$Decode$int)),
				A2(
					$author$project$Main$andMap,
					A2($author$project$Main$optionalField, 'last_applied', $elm$json$Json$Decode$int),
					A2(
						$author$project$Main$andMap,
						A3($author$project$Main$defaultField, 'current_term', 0, $elm$json$Json$Decode$int),
						A2(
							$author$project$Main$andMap,
							A2($author$project$Main$optionalField, 'leader_http_addr', $elm$json$Json$Decode$string),
							A2(
								$author$project$Main$andMap,
								A2($author$project$Main$optionalField, 'leader_id', $elm$json$Json$Decode$int),
								A2(
									$author$project$Main$andMap,
									A2($author$project$Main$optionalField, 'node_id', $elm$json$Json$Decode$int),
									A2(
										$author$project$Main$andMap,
										A3($author$project$Main$defaultField, 'role', 'single', $elm$json$Json$Decode$string),
										A2(
											$author$project$Main$andMap,
											A3($author$project$Main$defaultField, 'is_leader', false, $elm$json$Json$Decode$bool),
											A2(
												$author$project$Main$andMap,
												A3($author$project$Main$defaultField, 'clustered', false, $elm$json$Json$Decode$bool),
												A2(
													$author$project$Main$andMap,
													A3($author$project$Main$defaultField, 'enabled', false, $elm$json$Json$Decode$bool),
													$elm$json$Json$Decode$succeed($author$project$Main$ClusterStatus))))))))))))));
var $author$project$Main$fetchCluster = $elm$http$Http$get(
	{
		f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotCluster, $author$project$Main$clusterStatusDecoder),
		h: '/api/cluster'
	});
var $author$project$Main$GotFabric = function (a) {
	return {$: 11, a: a};
};
var $author$project$Main$FabricStatus = F5(
	function (wiresVersion, pending, approved, wires, alerts) {
		return {u: alerts, bT: approved, a9: pending, F: wires, dK: wiresVersion};
	});
var $author$project$Main$ApprovedWire = F4(
	function (wireId, pubkey, approvedAt, approvedBy) {
		return {cs: approvedAt, ct: approvedBy, aV: pubkey, c: wireId};
	});
var $author$project$Main$approvedWireDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$ApprovedWire,
	A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'pubkey', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'approved_at', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'approved_by', '', $elm$json$Json$Decode$string));
var $author$project$Main$FabricAlert = F3(
	function (at, wireId, message) {
		return {a1: at, a8: message, c: wireId};
	});
var $author$project$Main$fabricAlertDecoder = A4(
	$elm$json$Json$Decode$map3,
	$author$project$Main$FabricAlert,
	A3($author$project$Main$defaultField, 'at', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'wire_id', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'message', '', $elm$json$Json$Decode$string));
var $author$project$Main$PendingWire = F7(
	function (wireId, fingerprint, pubkey, firstSeen, lastSeen, reportedBy, observedPort) {
		return {bs: fingerprint, dX: firstSeen, b0: lastSeen, b5: observedPort, aV: pubkey, cc: reportedBy, c: wireId};
	});
var $author$project$Main$pendingWireDecoder = A8(
	$elm$json$Json$Decode$map7,
	$author$project$Main$PendingWire,
	A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'fingerprint', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'pubkey', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'first_seen', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'last_seen', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'reported_by', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'observed_port', '', $elm$json$Json$Decode$string));
var $author$project$Main$WireFabricLive = F6(
	function (isRoot, uplinkState, pathCost, hopCount, parentId, downstreamCount) {
		return {cL: downstreamCount, bu: hopCount, b$: isRoot, db: parentId, b8: pathCost, bG: uplinkState};
	});
var $author$project$Main$wireFabricLiveDecoder = A7(
	$elm$json$Json$Decode$map6,
	$author$project$Main$WireFabricLive,
	A2($author$project$Main$optionalField, 'is_root', $elm$json$Json$Decode$bool),
	A2($author$project$Main$optionalField, 'uplink_state', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'path_cost', $elm$json$Json$Decode$int),
	A2($author$project$Main$optionalField, 'hop_count', $elm$json$Json$Decode$int),
	A2($author$project$Main$optionalField, 'parent_id', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'downstream_count', $elm$json$Json$Decode$int));
var $author$project$Main$fabricStatusDecoder = A6(
	$elm$json$Json$Decode$map5,
	$author$project$Main$FabricStatus,
	A2($author$project$Main$optionalField, 'wires_version', $elm$json$Json$Decode$int),
	A3(
		$author$project$Main$defaultField,
		'pending',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$pendingWireDecoder)),
	A3(
		$author$project$Main$defaultField,
		'approved',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$approvedWireDecoder)),
	A3(
		$author$project$Main$defaultField,
		'wires',
		$elm$core$Dict$empty,
		$elm$json$Json$Decode$dict($author$project$Main$wireFabricLiveDecoder)),
	A3(
		$author$project$Main$defaultField,
		'alerts',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$fabricAlertDecoder)));
var $author$project$Main$fetchFabric = $elm$http$Http$get(
	{
		f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotFabric, $author$project$Main$fabricStatusDecoder),
		h: '/api/fabric'
	});
var $author$project$Main$GotIntentHistory = function (a) {
	return {$: 9, a: a};
};
var $author$project$Main$IntentGeneration = F4(
	function (generation, createdAt, author, note) {
		return {bU: author, cI: createdAt, r: generation, b4: note};
	});
var $author$project$Main$intentGenerationDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$IntentGeneration,
	$elm$json$Json$Decode$oneOf(
		_List_fromArray(
			[
				A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int),
				A2($elm$json$Json$Decode$field, 'gen', $elm$json$Json$Decode$int)
			])),
	A3($author$project$Main$defaultField, 'created_at', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'author', '', $elm$json$Json$Decode$string),
	$elm$json$Json$Decode$oneOf(
		_List_fromArray(
			[
				A2($elm$json$Json$Decode$field, 'note', $elm$json$Json$Decode$string),
				A2($elm$json$Json$Decode$field, 'comment', $elm$json$Json$Decode$string),
				$elm$json$Json$Decode$succeed('')
			])));
var $author$project$Main$intentHistoryDecoder = $elm$json$Json$Decode$oneOf(
	_List_fromArray(
		[
			A2(
			$elm$json$Json$Decode$field,
			'generations',
			$elm$json$Json$Decode$list($author$project$Main$intentGenerationDecoder)),
			A2(
			$elm$json$Json$Decode$field,
			'history',
			$elm$json$Json$Decode$list($author$project$Main$intentGenerationDecoder)),
			$elm$json$Json$Decode$list($author$project$Main$intentGenerationDecoder)
		]));
var $author$project$Main$fetchIntentHistory = $elm$http$Http$get(
	{
		f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotIntentHistory, $author$project$Main$intentHistoryDecoder),
		h: '/api/intent/history'
	});
var $author$project$Main$GotNetworks = function (a) {
	return {$: 8, a: a};
};
var $author$project$Main$NetworksSnapshot = F3(
	function (generation, networks, wires) {
		return {r: generation, i: networks, F: wires};
	});
var $author$project$Main$NetworkSummary = function (name) {
	return function (vlan) {
		return function (vlanName) {
			return function (kind) {
				return function (internet) {
					return function (mdnsReflect) {
						return function (allowFromMain) {
							return function (ipv4Subnet) {
								return function (security) {
									return function (hasPassphrase) {
										return function (radiusServer) {
											return function (radiusPort) {
												return function (hasRadiusSecret) {
													return function (txpower) {
														return function (txpowerDbm) {
															return function (bands) {
																return function (isolate) {
																	return function (assignedPorts) {
																		return {v: allowFromMain, cv: assignedPorts, A: bands, aA: hasPassphrase, aB: hasRadiusSecret, n: internet, c$: ipv4Subnet, s: isolate, y: kind, w: mdnsReflect, d: name, M: radiusPort, as: radiusServer, g: security, af: txpower, D: txpowerDbm, Q: vlan, eh: vlanName};
																	};
																};
															};
														};
													};
												};
											};
										};
									};
								};
							};
						};
					};
				};
			};
		};
	};
};
var $author$project$Main$NetworkAssignedPort = F3(
	function (wireId, wireName, portName) {
		return {aG: portName, c: wireId, co: wireName};
	});
var $author$project$Main$networkAssignedPortDecoder = A4(
	$elm$json$Json$Decode$map3,
	$author$project$Main$NetworkAssignedPort,
	A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'wire_name', '', $elm$json$Json$Decode$string),
	A2($elm$json$Json$Decode$field, 'port', $elm$json$Json$Decode$string));
var $author$project$Main$networkSummaryDecoder = A2(
	$author$project$Main$andMap,
	A3(
		$author$project$Main$defaultField,
		'assigned_ports',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$networkAssignedPortDecoder)),
	A2(
		$author$project$Main$andMap,
		A3($author$project$Main$defaultField, 'isolate', false, $elm$json$Json$Decode$bool),
		A2(
			$author$project$Main$andMap,
			A3(
				$author$project$Main$defaultField,
				'bands',
				_List_Nil,
				$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
			A2(
				$author$project$Main$andMap,
				A2($author$project$Main$optionalField, 'txpower_dbm', $elm$json$Json$Decode$int),
				A2(
					$author$project$Main$andMap,
					A3($author$project$Main$defaultField, 'txpower', 'auto', $elm$json$Json$Decode$string),
					A2(
						$author$project$Main$andMap,
						A3($author$project$Main$defaultField, 'has_radius_secret', false, $elm$json$Json$Decode$bool),
						A2(
							$author$project$Main$andMap,
							A2($author$project$Main$optionalField, 'radius_port', $elm$json$Json$Decode$int),
							A2(
								$author$project$Main$andMap,
								A2($author$project$Main$optionalField, 'radius_server', $elm$json$Json$Decode$string),
								A2(
									$author$project$Main$andMap,
									A3($author$project$Main$defaultField, 'has_passphrase', false, $elm$json$Json$Decode$bool),
									A2(
										$author$project$Main$andMap,
										A3($author$project$Main$defaultField, 'security', 'none', $elm$json$Json$Decode$string),
										A2(
											$author$project$Main$andMap,
											A2($author$project$Main$optionalField, 'ipv4_subnet', $elm$json$Json$Decode$string),
											A2(
												$author$project$Main$andMap,
												A3($author$project$Main$defaultField, 'allow_from_main', false, $elm$json$Json$Decode$bool),
												A2(
													$author$project$Main$andMap,
													A3($author$project$Main$defaultField, 'mdns_reflect', false, $elm$json$Json$Decode$bool),
													A2(
														$author$project$Main$andMap,
														A3($author$project$Main$defaultField, 'internet', true, $elm$json$Json$Decode$bool),
														A2(
															$author$project$Main$andMap,
															A3($author$project$Main$defaultField, 'kind', 'main', $elm$json$Json$Decode$string),
															A2(
																$author$project$Main$andMap,
																A2($author$project$Main$optionalField, 'vlan_name', $elm$json$Json$Decode$string),
																A2(
																	$author$project$Main$andMap,
																	A3($author$project$Main$defaultField, 'vlan', 0, $elm$json$Json$Decode$int),
																	A2(
																		$author$project$Main$andMap,
																		A2($elm$json$Json$Decode$field, 'name', $elm$json$Json$Decode$string),
																		$elm$json$Json$Decode$succeed($author$project$Main$NetworkSummary)))))))))))))))))));
var $author$project$Main$NetworkWireSummary = F7(
	function (wireId, name, board, connected, wanPort, availablePorts, portAssignments) {
		return {bH: availablePorts, bm: board, aM: connected, d: name, b9: portAssignments, ag: wanPort, c: wireId};
	});
var $author$project$Main$networkWireSummaryDecoder = A8(
	$elm$json$Json$Decode$map7,
	$author$project$Main$NetworkWireSummary,
	A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'name', '', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'board', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'connected', false, $elm$json$Json$Decode$bool),
	A2($author$project$Main$optionalField, 'wan_port', $elm$json$Json$Decode$string),
	A3(
		$author$project$Main$defaultField,
		'available_ports',
		_List_Nil,
		$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
	A3(
		$author$project$Main$defaultField,
		'port_assignments',
		$elm$core$Dict$empty,
		$elm$json$Json$Decode$dict($elm$json$Json$Decode$string)));
var $author$project$Main$networksSnapshotDecoder = A4(
	$elm$json$Json$Decode$map3,
	$author$project$Main$NetworksSnapshot,
	A2($author$project$Main$optionalField, 'generation', $elm$json$Json$Decode$int),
	A3(
		$author$project$Main$defaultField,
		'networks',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$networkSummaryDecoder)),
	A3(
		$author$project$Main$defaultField,
		'wires',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$networkWireSummaryDecoder)));
var $author$project$Main$fetchNetworks = $elm$http$Http$get(
	{
		f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotNetworks, $author$project$Main$networksSnapshotDecoder),
		h: '/api/networks'
	});
var $author$project$Main$GotRf = function (a) {
	return {$: 13, a: a};
};
var $author$project$Main$RfStatus = F3(
	function (plan, telemetry, roamingSummary) {
		return {dh: plan, dt: roamingSummary, O: telemetry};
	});
var $author$project$Main$RfPlan = F5(
	function (version, computedAt, backhaulChannel, backhaulBand, assignments) {
		return {cw: assignments, cx: backhaulBand, cy: backhaulChannel, cF: computedAt, cn: version};
	});
var $author$project$Main$RadioAssignment = F3(
	function (channel, htmode, txpowerDbm) {
		return {a3: channel, cZ: htmode, D: txpowerDbm};
	});
var $author$project$Main$radioAssignmentDecoder = A4(
	$elm$json$Json$Decode$map3,
	$author$project$Main$RadioAssignment,
	A2($elm$json$Json$Decode$field, 'channel', $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'htmode', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'txpower_dbm', 0, $elm$json$Json$Decode$int));
var $author$project$Main$rfPlanDecoder = A6(
	$elm$json$Json$Decode$map5,
	$author$project$Main$RfPlan,
	A2($elm$json$Json$Decode$field, 'version', $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'computed_at', '', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'backhaul_channel', $elm$json$Json$Decode$int),
	A2($author$project$Main$optionalField, 'backhaul_band', $elm$json$Json$Decode$string),
	A3(
		$author$project$Main$defaultField,
		'assignments',
		$elm$core$Dict$empty,
		$elm$json$Json$Decode$dict(
			$elm$json$Json$Decode$dict($author$project$Main$radioAssignmentDecoder))));
var $author$project$Main$WireRoamingSummary = F4(
	function (usteerEnabled, usteerSsids, usteerPeerAddrs, bss) {
		return {cB: bss, cm: usteerEnabled, bf: usteerPeerAddrs, bS: usteerSsids};
	});
var $author$project$Main$BssRoamingSummary = F7(
	function (macaddr, mobilityDomain, nasid, wpaKeyMgmt, r0khCount, r1khCount, rrmNeighborsCount) {
		return {c4: macaddr, c8: mobilityDomain, d1: nasid, dn: r0khCount, $7: r1khCount, dv: rrmNeighborsCount, dL: wpaKeyMgmt};
	});
var $author$project$Main$bssRoamingSummaryDecoder = A8(
	$elm$json$Json$Decode$map7,
	$author$project$Main$BssRoamingSummary,
	A3($author$project$Main$defaultField, 'macaddr', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'mobility_domain', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'nasid', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'wpa_key_mgmt', '', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'r0kh_count', 0, $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'r1kh_count', 0, $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'rrm_neighbors_count', 0, $elm$json$Json$Decode$int));
var $author$project$Main$wireRoamingSummaryDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$WireRoamingSummary,
	A3($author$project$Main$defaultField, 'usteer_enabled', false, $elm$json$Json$Decode$bool),
	A3(
		$author$project$Main$defaultField,
		'usteer_ssids',
		_List_Nil,
		$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
	A3(
		$author$project$Main$defaultField,
		'usteer_peer_addrs',
		_List_Nil,
		$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
	A3(
		$author$project$Main$defaultField,
		'bss',
		$elm$core$Dict$empty,
		$elm$json$Json$Decode$dict(
			$elm$json$Json$Decode$dict($author$project$Main$bssRoamingSummaryDecoder))));
var $author$project$Main$WireTelemetry = F2(
	function (wireId, radioCount) {
		return {d5: radioCount, c: wireId};
	});
var $author$project$Main$wireTelemetryRfDecoder = A3(
	$elm$json$Json$Decode$map2,
	$author$project$Main$WireTelemetry,
	A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
	A2(
		$elm$json$Json$Decode$map,
		$elm$core$List$length,
		A3(
			$author$project$Main$defaultField,
			'radios',
			_List_Nil,
			$elm$json$Json$Decode$list($elm$json$Json$Decode$value))));
var $author$project$Main$rfStatusDecoder = A4(
	$elm$json$Json$Decode$map3,
	$author$project$Main$RfStatus,
	A2($author$project$Main$optionalField, 'plan', $author$project$Main$rfPlanDecoder),
	A3(
		$author$project$Main$defaultField,
		'telemetry',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$wireTelemetryRfDecoder)),
	A3(
		$author$project$Main$defaultField,
		'roaming_summary',
		$elm$core$Dict$empty,
		$elm$json$Json$Decode$dict($author$project$Main$wireRoamingSummaryDecoder)));
var $author$project$Main$fetchRf = $elm$http$Http$get(
	{
		f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotRf, $author$project$Main$rfStatusDecoder),
		h: '/api/rf'
	});
var $author$project$Main$GotTailscale = function (a) {
	return {$: 10, a: a};
};
var $elm$url$Url$percentEncode = _Url_percentEncode;
var $author$project$Main$TailscaleLive = F4(
	function (backendState, hostname, tailscaleIps, authUrl) {
		return {aj: authUrl, bI: backendState, cY: hostname, dD: tailscaleIps};
	});
var $author$project$Main$tailscaleLiveDecoder = A5(
	$elm$json$Json$Decode$map4,
	$author$project$Main$TailscaleLive,
	A3($author$project$Main$defaultField, 'backend_state', 'Unknown', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'hostname', $elm$json$Json$Decode$string),
	A3(
		$author$project$Main$defaultField,
		'tailscale_ips',
		_List_Nil,
		$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
	A2($author$project$Main$optionalField, 'auth_url', $elm$json$Json$Decode$string));
var $author$project$Main$fetchTailscale = function (wireId) {
	var qs = $elm$core$String$isEmpty(wireId) ? '' : ('?wire=' + $elm$url$Url$percentEncode(wireId));
	return $elm$http$Http$get(
		{
			f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotTailscale, $author$project$Main$tailscaleLiveDecoder),
			h: '/api/tailscale' + qs
		});
};
var $author$project$Main$GotTelemetry = function (a) {
	return {$: 17, a: a};
};
var $author$project$Main$TelemetryPayload = F2(
	function (snapshots, alerts) {
		return {u: alerts, cg: snapshots};
	});
var $author$project$Main$WireTelemetrySnapshot = function (wireId) {
	return function (collectedAt) {
		return function (connected) {
			return function (memTotalKb) {
				return function (memAvailableKb) {
					return function (oomKillCount) {
						return function (degraded) {
							return function (uplinkState) {
								return function (pathCost) {
									return function (parentId) {
										return function (hopCount) {
											return function (downstreamCount) {
												return function (backhaulPhyRateMbps) {
													return function (reparentCount10m) {
														return function (rstpTcCount) {
															return function (configGeneration) {
																return function (expectedGeneration) {
																	return function (configDrifted) {
																		return function (driftedFiles) {
																			return function (rollbackCount) {
																				return function (lastRollbackReason) {
																					return function (firmwareVersion) {
																						return {cz: backhaulPhyRateMbps, dS: collectedAt, cG: configDrifted, cH: configGeneration, aM: connected, dT: degraded, cL: downstreamCount, bY: driftedFiles, cP: expectedGeneration, cQ: firmwareVersion, bu: hopCount, c2: lastRollbackReason, c6: memAvailableKb, c7: memTotalKb, b7: oomKillCount, db: parentId, b8: pathCost, d7: reparentCount10m, du: rollbackCount, dw: rstpTcCount, bG: uplinkState, c: wireId};
																					};
																				};
																			};
																		};
																	};
																};
															};
														};
													};
												};
											};
										};
									};
								};
							};
						};
					};
				};
			};
		};
	};
};
var $author$project$Main$wireTelemetrySnapshotDecoder = A2(
	$author$project$Main$andMap,
	A2($author$project$Main$optionalField, 'firmware_version', $elm$json$Json$Decode$string),
	A2(
		$author$project$Main$andMap,
		A2($author$project$Main$optionalField, 'last_rollback_reason', $elm$json$Json$Decode$string),
		A2(
			$author$project$Main$andMap,
			A3($author$project$Main$defaultField, 'rollback_count', 0, $elm$json$Json$Decode$int),
			A2(
				$author$project$Main$andMap,
				A3(
					$author$project$Main$defaultField,
					'drifted_files',
					_List_Nil,
					$elm$json$Json$Decode$list($elm$json$Json$Decode$string)),
				A2(
					$author$project$Main$andMap,
					A3($author$project$Main$defaultField, 'config_drifted', false, $elm$json$Json$Decode$bool),
					A2(
						$author$project$Main$andMap,
						A2($author$project$Main$optionalField, 'expected_generation', $elm$json$Json$Decode$int),
						A2(
							$author$project$Main$andMap,
							A2($author$project$Main$optionalField, 'config_generation', $elm$json$Json$Decode$int),
							A2(
								$author$project$Main$andMap,
								A3($author$project$Main$defaultField, 'rstp_tc_count', 0, $elm$json$Json$Decode$int),
								A2(
									$author$project$Main$andMap,
									A3($author$project$Main$defaultField, 'reparent_count_10m', 0, $elm$json$Json$Decode$int),
									A2(
										$author$project$Main$andMap,
										A2($author$project$Main$optionalField, 'backhaul_phy_rate_mbps', $elm$json$Json$Decode$int),
										A2(
											$author$project$Main$andMap,
											A3($author$project$Main$defaultField, 'downstream_count', 0, $elm$json$Json$Decode$int),
											A2(
												$author$project$Main$andMap,
												A2($author$project$Main$optionalField, 'hop_count', $elm$json$Json$Decode$int),
												A2(
													$author$project$Main$andMap,
													A2($author$project$Main$optionalField, 'parent_id', $elm$json$Json$Decode$string),
													A2(
														$author$project$Main$andMap,
														A2($author$project$Main$optionalField, 'path_cost', $elm$json$Json$Decode$int),
														A2(
															$author$project$Main$andMap,
															A2($author$project$Main$optionalField, 'uplink_state', $elm$json$Json$Decode$string),
															A2(
																$author$project$Main$andMap,
																A2($author$project$Main$optionalField, 'degraded', $elm$json$Json$Decode$bool),
																A2(
																	$author$project$Main$andMap,
																	A3($author$project$Main$defaultField, 'oom_kill_count', 0, $elm$json$Json$Decode$int),
																	A2(
																		$author$project$Main$andMap,
																		A2($author$project$Main$optionalField, 'memavailable_kb', $elm$json$Json$Decode$int),
																		A2(
																			$author$project$Main$andMap,
																			A2($author$project$Main$optionalField, 'memtotal_kb', $elm$json$Json$Decode$int),
																			A2(
																				$author$project$Main$andMap,
																				A3($author$project$Main$defaultField, 'connected', false, $elm$json$Json$Decode$bool),
																				A2(
																					$author$project$Main$andMap,
																					A3($author$project$Main$defaultField, 'collected_at', '', $elm$json$Json$Decode$string),
																					A2(
																						$author$project$Main$andMap,
																						A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
																						$elm$json$Json$Decode$succeed($author$project$Main$WireTelemetrySnapshot)))))))))))))))))))))));
var $author$project$Main$telemetryPayloadDecoder = A3(
	$elm$json$Json$Decode$map2,
	$author$project$Main$TelemetryPayload,
	A3(
		$author$project$Main$defaultField,
		'snapshots',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$wireTelemetrySnapshotDecoder)),
	A3(
		$author$project$Main$defaultField,
		'alerts',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$alertDecoder)));
var $author$project$Main$fetchTelemetry = function (collect) {
	var qs = collect ? '?collect=true' : '';
	return $elm$http$Http$get(
		{
			f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotTelemetry, $author$project$Main$telemetryPayloadDecoder),
			h: '/api/telemetry' + qs
		});
};
var $author$project$Main$UpgradeRun = F9(
	function (runId, targetRelease, state, currentWave, totalWaves, startedAt, finishedAt, error, wires) {
		return {bV: currentWave, bJ: error, bZ: finishedAt, by: runId, ci: startedAt, aY: state, au: targetRelease, bR: totalWaves, F: wires};
	});
var $author$project$Main$UpgradeWireStatus = F9(
	function (runId, wireId, wave, state, startedAt, finishedAt, fromVersion, toVersion, error) {
		return {bJ: error, bZ: finishedAt, cT: fromVersion, by: runId, ci: startedAt, aY: state, dE: toVersion, dH: wave, c: wireId};
	});
var $author$project$Main$upgradeWireStatusDecoder = A2(
	$author$project$Main$andMap,
	A2($author$project$Main$optionalField, 'error', $elm$json$Json$Decode$string),
	A2(
		$author$project$Main$andMap,
		A2($author$project$Main$optionalField, 'to_version', $elm$json$Json$Decode$string),
		A2(
			$author$project$Main$andMap,
			A2($author$project$Main$optionalField, 'from_version', $elm$json$Json$Decode$string),
			A2(
				$author$project$Main$andMap,
				A2($author$project$Main$optionalField, 'finished_at', $elm$json$Json$Decode$string),
				A2(
					$author$project$Main$andMap,
					A2($author$project$Main$optionalField, 'started_at', $elm$json$Json$Decode$string),
					A2(
						$author$project$Main$andMap,
						A2($elm$json$Json$Decode$field, 'state', $elm$json$Json$Decode$string),
						A2(
							$author$project$Main$andMap,
							A3($author$project$Main$defaultField, 'wave', 0, $elm$json$Json$Decode$int),
							A2(
								$author$project$Main$andMap,
								A2($elm$json$Json$Decode$field, 'wire_id', $elm$json$Json$Decode$string),
								A2(
									$author$project$Main$andMap,
									A3($author$project$Main$defaultField, 'run_id', '', $elm$json$Json$Decode$string),
									$elm$json$Json$Decode$succeed($author$project$Main$UpgradeWireStatus))))))))));
var $author$project$Main$upgradeRunDecoder = A2(
	$author$project$Main$andMap,
	A3(
		$author$project$Main$defaultField,
		'wires',
		_List_Nil,
		$elm$json$Json$Decode$list($author$project$Main$upgradeWireStatusDecoder)),
	A2(
		$author$project$Main$andMap,
		A2($author$project$Main$optionalField, 'error', $elm$json$Json$Decode$string),
		A2(
			$author$project$Main$andMap,
			A2($author$project$Main$optionalField, 'finished_at', $elm$json$Json$Decode$string),
			A2(
				$author$project$Main$andMap,
				A3($author$project$Main$defaultField, 'started_at', '', $elm$json$Json$Decode$string),
				A2(
					$author$project$Main$andMap,
					A3($author$project$Main$defaultField, 'total_waves', 0, $elm$json$Json$Decode$int),
					A2(
						$author$project$Main$andMap,
						A3($author$project$Main$defaultField, 'current_wave', 0, $elm$json$Json$Decode$int),
						A2(
							$author$project$Main$andMap,
							A2($elm$json$Json$Decode$field, 'state', $elm$json$Json$Decode$string),
							A2(
								$author$project$Main$andMap,
								A2($elm$json$Json$Decode$field, 'target_release', $elm$json$Json$Decode$string),
								A2(
									$author$project$Main$andMap,
									A2($elm$json$Json$Decode$field, 'run_id', $elm$json$Json$Decode$string),
									$elm$json$Json$Decode$succeed($author$project$Main$UpgradeRun))))))))));
var $author$project$Main$fetchUpgrades = function (tagger) {
	return $elm$http$Http$get(
		{
			f: A2(
				$author$project$Main$expectJsonWithError,
				tagger,
				A2(
					$elm$json$Json$Decode$field,
					'runs',
					$elm$json$Json$Decode$list($author$project$Main$upgradeRunDecoder))),
			h: '/api/upgrades'
		});
};
var $elm$core$List$filter = F2(
	function (isGood, list) {
		return A3(
			$elm$core$List$foldr,
			F2(
				function (x, xs) {
					return isGood(x) ? A2($elm$core$List$cons, x, xs) : xs;
				}),
			_List_Nil,
			list);
	});
var $author$project$Main$formatApiError = F2(
	function (action, err) {
		switch (err.$) {
			case 0:
				if (err.a === 503) {
					var msg = err.b;
					return 'Service unavailable (503) — ' + msg;
				} else {
					var code = err.a;
					var msg = err.b;
					return $elm$core$String$isEmpty(msg) ? (action + (' failed (HTTP ' + ($elm$core$String$fromInt(code) + ')'))) : msg;
				}
			case 1:
				var msg = err.a;
				return msg;
			case 2:
				return action + ' timed out';
			case 3:
				var msg = err.a;
				return action + (' returned unexpected JSON: ' + msg);
			default:
				var url = err.a;
				return 'Invalid URL: ' + url;
		}
	});
var $elm$core$List$isEmpty = function (xs) {
	if (!xs.b) {
		return true;
	} else {
		return false;
	}
};
var $author$project$Main$isEnterpriseSecurity = function (sec) {
	return A2(
		$elm$core$List$member,
		sec,
		_List_fromArray(
			['wpa3-mixed', 'wpa3', 'wpa2']));
};
var $author$project$Main$isExpertOnlyTab = function (tab) {
	switch (tab) {
		case 0:
			return false;
		case 1:
			return false;
		default:
			return true;
	}
};
var $author$project$Main$isPskSecurity = function (sec) {
	return A2(
		$elm$core$List$member,
		sec,
		_List_fromArray(
			['sae-mixed', 'sae', 'psk2']));
};
var $author$project$Main$keepLoadedOrLoading = function (st) {
	if (st.$ === 2) {
		var x = st.a;
		return $author$project$Main$Loaded(x);
	} else {
		return $author$project$Main$Loading;
	}
};
var $elm$core$Platform$Cmd$none = $elm$core$Platform$Cmd$batch(_List_Nil);
var $author$project$Main$loadTabData = F2(
	function (tab, model) {
		var _v0 = model.ae;
		if (_v0.$ === 2) {
			var snap = _v0.a;
			if (_Utils_eq(snap.r, $elm$core$Maybe$Nothing)) {
				return _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
			} else {
				switch (tab) {
					case 0:
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									m: $author$project$Main$keepLoadedOrLoading(model.m),
									a: model.a + 4,
									ao: $author$project$Main$keepLoadedOrLoading(model.ao),
									i: $author$project$Main$keepLoadedOrLoading(model.i)
								}),
							$elm$core$Platform$Cmd$batch(
								_List_fromArray(
									[
										$author$project$Main$fetchStatus(0),
										$author$project$Main$fetchFabric,
										$author$project$Main$fetchNetworks,
										$author$project$Main$fetchIntentHistory
									])));
					case 1:
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									a: model.a + 1,
									i: $author$project$Main$keepLoadedOrLoading(model.i)
								}),
							$author$project$Main$fetchNetworks);
					case 2:
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									ak: $author$project$Main$keepLoadedOrLoading(model.ak),
									m: $author$project$Main$keepLoadedOrLoading(model.m),
									a: model.a + 2
								}),
							$elm$core$Platform$Cmd$batch(
								_List_fromArray(
									[$author$project$Main$fetchFabric, $author$project$Main$fetchBackhaul])));
					case 3:
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									a: model.a + 1,
									ad: $author$project$Main$keepLoadedOrLoading(model.ad)
								}),
							$author$project$Main$fetchRf);
					case 4:
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									a: model.a + 1,
									E: $author$project$Main$keepLoadedOrLoading(model.E)
								}),
							$author$project$Main$fetchUpgrades($author$project$Main$GotUpgrades));
					case 5:
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									u: $author$project$Main$keepLoadedOrLoading(model.u),
									a: model.a + 2,
									O: $author$project$Main$keepLoadedOrLoading(model.O)
								}),
							$elm$core$Platform$Cmd$batch(
								_List_fromArray(
									[
										$author$project$Main$fetchAlerts(model.N),
										$author$project$Main$fetchTelemetry(false)
									])));
					default:
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									x: $author$project$Main$keepLoadedOrLoading(model.x),
									a: model.a + 1
								}),
							$author$project$Main$fetchCluster);
				}
			}
		} else {
			return _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
		}
	});
var $elm$core$Maybe$map = F2(
	function (f, maybe) {
		if (!maybe.$) {
			var value = maybe.a;
			return $elm$core$Maybe$Just(
				f(value));
		} else {
			return $elm$core$Maybe$Nothing;
		}
	});
var $elm$core$Basics$neq = _Utils_notEqual;
var $author$project$Main$networkFormForKind = function (rawKind) {
	var kind = $author$project$Main$normalizeNetworkKind(rawKind);
	var policy = $author$project$Main$defaultPolicyForKind(kind);
	var defaultSecurity = (kind === 'iot') ? 'psk2' : 'sae-mixed';
	return {v: policy.v, A: _List_Nil, aA: false, aB: false, n: policy.n, s: policy.s, y: kind, w: policy.w, d: '', aT: $elm$core$Maybe$Nothing, o: '', M: '1812', ar: '', as: '', g: defaultSecurity, af: 'auto', D: '', Q: ''};
};
var $author$project$Main$networkKey = function (net) {
	return net.C + ('\u0000' + net.Y);
};
var $elm$core$Result$map = F2(
	function (func, ra) {
		if (!ra.$) {
			var a = ra.a;
			return $elm$core$Result$Ok(
				func(a));
		} else {
			var e = ra.a;
			return $elm$core$Result$Err(e);
		}
	});
var $author$project$Main$parseIntList = function (raw) {
	var tokens = A2(
		$elm$core$List$filter,
		A2($elm$core$Basics$composeL, $elm$core$Basics$not, $elm$core$String$isEmpty),
		A2(
			$elm$core$List$map,
			$elm$core$String$trim,
			A2($elm$core$String$split, ',', raw)));
	var step = F2(
		function (tok, acc) {
			if (acc.$ === 1) {
				var e = acc.a;
				return $elm$core$Result$Err(e);
			} else {
				var vals = acc.a;
				var _v1 = $elm$core$String$toInt(tok);
				if (!_v1.$) {
					var n = _v1.a;
					return (n > 0) ? $elm$core$Result$Ok(
						A2($elm$core$List$cons, n, vals)) : $elm$core$Result$Err('Invalid node ID: ' + tok);
				} else {
					return $elm$core$Result$Err('Invalid node ID: ' + tok);
				}
			}
		});
	return A2(
		$elm$core$Result$map,
		$elm$core$List$reverse,
		A3(
			$elm$core$List$foldl,
			step,
			$elm$core$Result$Ok(_List_Nil),
			tokens));
};
var $author$project$Main$plural = function (n) {
	return (n === 1) ? '' : 's';
};
var $author$project$Main$GotWifiScan = function (a) {
	return {$: 44, a: a};
};
var $author$project$Main$WifiNetwork = F6(
	function (ssid, bssid, band, channel, security, signalDbm) {
		return {Y: band, T: bssid, a3: channel, g: security, dy: signalDbm, C: ssid};
	});
var $author$project$Main$wifiNetworkDecoder = A7(
	$elm$json$Json$Decode$map6,
	$author$project$Main$WifiNetwork,
	A2($elm$json$Json$Decode$field, 'ssid', $elm$json$Json$Decode$string),
	A2($author$project$Main$optionalField, 'bssid', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'band', '5g', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'channel', 0, $elm$json$Json$Decode$int),
	A3($author$project$Main$defaultField, 'security', 'none', $elm$json$Json$Decode$string),
	A3($author$project$Main$defaultField, 'signal_dbm', 0, $elm$json$Json$Decode$int));
var $author$project$Main$scanWifi = function (wireId) {
	var qs = $elm$core$String$isEmpty(wireId) ? '' : ('?wire=' + $elm$url$Url$percentEncode(wireId));
	return $elm$http$Http$get(
		{
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotWifiScan,
				A3(
					$author$project$Main$defaultField,
					'networks',
					_List_Nil,
					$elm$json$Json$Decode$list($author$project$Main$wifiNetworkDecoder))),
			h: '/api/wifi/scan' + qs
		});
};
var $author$project$Main$GotAbortUpgradeResult = F2(
	function (a, b) {
		return {$: 131, a: a, b: b};
	});
var $elm$http$Http$jsonBody = function (value) {
	return A2(
		_Http_pair,
		'application/json',
		A2($elm$json$Json$Encode$encode, 0, value));
};
var $elm$json$Json$Encode$object = function (pairs) {
	return _Json_wrap(
		A3(
			$elm$core$List$foldl,
			F2(
				function (_v0, obj) {
					var k = _v0.a;
					var v = _v0.b;
					return A3(_Json_addField, k, v, obj);
				}),
			_Json_emptyObject(0),
			pairs));
};
var $elm$http$Http$post = function (r) {
	return $elm$http$Http$request(
		{j: r.j, f: r.f, cV: _List_Nil, d$: 'POST', ed: $elm$core$Maybe$Nothing, dF: $elm$core$Maybe$Nothing, h: r.h});
};
var $elm$json$Json$Encode$string = _Json_wrap;
var $author$project$Main$submitAbortUpgrade = function (runId) {
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(
				$elm$json$Json$Encode$object(
					_List_fromArray(
						[
							_Utils_Tuple2(
							'run_id',
							$elm$json$Json$Encode$string(runId))
						]))),
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotAbortUpgradeResult(runId),
				A3($author$project$Main$defaultField, 'aborted', true, $elm$json$Json$Decode$bool)),
			h: '/api/upgrades/abort'
		});
};
var $author$project$Main$GotAckAlertsResult = function (a) {
	return {$: 136, a: a};
};
var $elm$json$Json$Encode$bool = _Json_wrap;
var $elm$json$Json$Encode$int = _Json_wrap;
var $author$project$Main$submitAckAlert = F2(
	function (maybeId, ackAll) {
		var fields = function () {
			if (!maybeId.$) {
				var aid = maybeId.a;
				return _List_fromArray(
					[
						_Utils_Tuple2(
						'id',
						$elm$json$Json$Encode$int(aid)),
						_Utils_Tuple2(
						'all',
						$elm$json$Json$Encode$bool(false))
					]);
			} else {
				return _List_fromArray(
					[
						_Utils_Tuple2(
						'all',
						$elm$json$Json$Encode$bool(ackAll))
					]);
			}
		}();
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(
					$elm$json$Json$Encode$object(fields)),
				f: A2(
					$author$project$Main$expectJsonWithError,
					$author$project$Main$GotAckAlertsResult,
					A3($author$project$Main$defaultField, 'acked', 0, $elm$json$Json$Decode$int)),
				h: '/api/alerts/ack'
			});
	});
var $author$project$Main$GotAddMemberResult = function (a) {
	return {$: 152, a: a};
};
var $author$project$Main$submitAddMember = F2(
	function (nodeId, af) {
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(
					$elm$json$Json$Encode$object(
						_List_fromArray(
							[
								_Utils_Tuple2(
								'node_id',
								$elm$json$Json$Encode$int(nodeId)),
								_Utils_Tuple2(
								'pubkey',
								$elm$json$Json$Encode$string(
									$elm$core$String$trim(af.aV))),
								_Utils_Tuple2(
								'mgmt_endpoint',
								$elm$json$Json$Encode$string(
									$elm$core$String$trim(af.aS))),
								_Utils_Tuple2(
								'raft_addr',
								$elm$json$Json$Encode$string(
									$elm$core$String$trim(af.aW))),
								_Utils_Tuple2(
								'http_addr',
								$elm$json$Json$Encode$string(
									$elm$core$String$trim(af.aQ)))
							]))),
				f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotAddMemberResult, $author$project$Main$clusterStatusDecoder),
				h: '/api/cluster/add-member'
			});
	});
var $author$project$Main$GotArmPortResult = F3(
	function (a, b, c) {
		return {$: 117, a: a, b: b, c: c};
	});
var $elm$json$Json$Encode$null = _Json_encodeNull;
var $author$project$Main$submitArmPort = function (af) {
	var portText = $elm$core$String$trim(af.aG);
	var durationVal = A2(
		$elm$core$Maybe$withDefault,
		$elm$json$Json$Encode$null,
		A2(
			$elm$core$Maybe$map,
			$elm$json$Json$Encode$int,
			$elm$core$String$toInt(
				$elm$core$String$trim(af.br))));
	var body = $elm$json$Json$Encode$object(
		_List_fromArray(
			[
				_Utils_Tuple2(
				'wire_id',
				$elm$json$Json$Encode$string(af.c)),
				_Utils_Tuple2(
				'port',
				$elm$json$Json$Encode$string(portText)),
				_Utils_Tuple2('duration_s', durationVal)
			]));
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(body),
			f: A2(
				$author$project$Main$expectJsonWithError,
				A2($author$project$Main$GotArmPortResult, af.c, portText),
				$elm$json$Json$Decode$succeed('ok')),
			h: '/api/fabric/arm-port'
		});
};
var $author$project$Main$GotAssignPortResult = F4(
	function (a, b, c, d) {
		return {$: 104, a: a, b: b, c: c, d: d};
	});
var $author$project$Main$submitAssignNetworkPort = F3(
	function (wireId, portName, maybeNet) {
		var body = $elm$json$Json$Encode$object(
			_List_fromArray(
				[
					_Utils_Tuple2(
					'wire_id',
					$elm$json$Json$Encode$string(wireId)),
					_Utils_Tuple2(
					'port',
					$elm$json$Json$Encode$string(portName)),
					_Utils_Tuple2(
					'network',
					A2(
						$elm$core$Maybe$withDefault,
						$elm$json$Json$Encode$null,
						A2($elm$core$Maybe$map, $elm$json$Json$Encode$string, maybeNet)))
				]));
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(body),
				f: A2(
					$author$project$Main$expectJsonWithError,
					A3($author$project$Main$GotAssignPortResult, wireId, portName, maybeNet),
					A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
				h: '/api/networks/ports'
			});
	});
var $author$project$Main$GotCaptivePortalResult = F2(
	function (a, b) {
		return {$: 57, a: a, b: b};
	});
var $author$project$Main$encodeNullableTrimmed = function (raw) {
	var trimmed = $elm$core$String$trim(raw);
	return $elm$core$String$isEmpty(trimmed) ? $elm$json$Json$Encode$null : $elm$json$Json$Encode$string(trimmed);
};
var $author$project$Main$submitCaptivePortal = F3(
	function (wireId, name, enabled) {
		var body = $elm$json$Json$Encode$object(
			_List_fromArray(
				[
					_Utils_Tuple2(
					'wire_id',
					$author$project$Main$encodeNullableTrimmed(wireId)),
					_Utils_Tuple2(
					'name',
					$elm$json$Json$Encode$string(name)),
					_Utils_Tuple2(
					'enabled',
					$elm$json$Json$Encode$bool(enabled))
				]));
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(body),
				f: A2(
					$author$project$Main$expectJsonWithError,
					$author$project$Main$GotCaptivePortalResult(enabled),
					A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
				h: '/api/wifi/captive-portal'
			});
	});
var $author$project$Main$GotCellularUpdateResult = F2(
	function (a, b) {
		return {$: 74, a: a, b: b};
	});
var $author$project$Main$submitCellular = F2(
	function (wireId, cf) {
		var mtuVal = cf.e ? A2(
			$elm$core$Maybe$withDefault,
			$elm$json$Json$Encode$null,
			A2(
				$elm$core$Maybe$map,
				$elm$json$Json$Encode$int,
				$elm$core$String$toInt(
					$elm$core$String$trim(cf.aE)))) : $elm$json$Json$Encode$null;
		var metricVal = cf.e ? A2(
			$elm$core$Maybe$withDefault,
			$elm$json$Json$Encode$null,
			A2(
				$elm$core$Maybe$map,
				$elm$json$Json$Encode$int,
				$elm$core$String$toInt(
					$elm$core$String$trim(cf.ap)))) : $elm$json$Json$Encode$null;
		var body = $elm$json$Json$Encode$object(
			_List_fromArray(
				[
					_Utils_Tuple2(
					'wire_id',
					$author$project$Main$encodeNullableTrimmed(wireId)),
					_Utils_Tuple2(
					'enabled',
					$elm$json$Json$Encode$bool(cf.e)),
					_Utils_Tuple2(
					'device',
					cf.e ? $author$project$Main$encodeNullableTrimmed(cf.aa) : $elm$json$Json$Encode$null),
					_Utils_Tuple2(
					'apn',
					cf.e ? $author$project$Main$encodeNullableTrimmed(cf.ay) : $elm$json$Json$Encode$null),
					_Utils_Tuple2('mtu', mtuVal),
					_Utils_Tuple2('metric', metricVal)
				]));
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(body),
				f: A2(
					$author$project$Main$expectJsonWithError,
					$author$project$Main$GotCellularUpdateResult(cf.e),
					A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
				h: '/api/uplinks/cellular'
			});
	});
var $author$project$Main$GotDeleteNetworkResult = F2(
	function (a, b) {
		return {$: 99, a: a, b: b};
	});
var $author$project$Main$submitDeleteNetwork = function (netName) {
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(
				$elm$json$Json$Encode$object(
					_List_fromArray(
						[
							_Utils_Tuple2(
							'name',
							$elm$json$Json$Encode$string(netName))
						]))),
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotDeleteNetworkResult(netName),
				A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
			h: '/api/networks/delete'
		});
};
var $author$project$Main$GotJoinResult = F2(
	function (a, b) {
		return {$: 55, a: a, b: b};
	});
var $author$project$Main$submitJoinWifi = F2(
	function (wireId, jf) {
		var ssid = $elm$core$String$trim(jf.C);
		var body = $elm$json$Json$Encode$object(
			_List_fromArray(
				[
					_Utils_Tuple2(
					'wire_id',
					$author$project$Main$encodeNullableTrimmed(wireId)),
					_Utils_Tuple2(
					'device',
					$elm$json$Json$Encode$string(jf.Y)),
					_Utils_Tuple2(
					'ssid',
					$elm$json$Json$Encode$string(ssid)),
					_Utils_Tuple2(
					'bssid',
					$author$project$Main$encodeNullableTrimmed(jf.T)),
					_Utils_Tuple2(
					'security',
					$elm$json$Json$Encode$string(jf.g)),
					_Utils_Tuple2(
					'passphrase',
					(jf.g === 'none') ? $elm$json$Json$Encode$null : $elm$json$Json$Encode$string(jf.o)),
					_Utils_Tuple2(
					'untrusted',
					$elm$json$Json$Encode$bool(jf.aI)),
					_Utils_Tuple2(
					'captive_portal',
					$elm$json$Json$Encode$bool(jf.al))
				]));
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(body),
				f: A2(
					$author$project$Main$expectJsonWithError,
					$author$project$Main$GotJoinResult(ssid),
					A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
				h: '/api/wifi/join'
			});
	});
var $author$project$Main$GotMeshingResult = F2(
	function (a, b) {
		return {$: 119, a: a, b: b};
	});
var $author$project$Main$submitMeshing = function (enabled) {
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(
				$elm$json$Json$Encode$object(
					_List_fromArray(
						[
							_Utils_Tuple2(
							'enabled',
							$elm$json$Json$Encode$bool(enabled))
						]))),
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotMeshingResult(enabled),
				A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
			h: '/api/fabric/meshing'
		});
};
var $author$project$Main$GotPromoteVotersResult = function (a) {
	return {$: 155, a: a};
};
var $elm$json$Json$Encode$list = F2(
	function (func, entries) {
		return _Json_wrap(
			A3(
				$elm$core$List$foldl,
				_Json_addEntry(func),
				_Json_emptyArray(0),
				entries));
	});
var $author$project$Main$submitPromoteVoters = function (voterIds) {
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(
				$elm$json$Json$Encode$object(
					_List_fromArray(
						[
							_Utils_Tuple2(
							'voter_ids',
							A2($elm$json$Json$Encode$list, $elm$json$Json$Encode$int, voterIds))
						]))),
			f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotPromoteVotersResult, $author$project$Main$clusterStatusDecoder),
			h: '/api/cluster/promote-voters'
		});
};
var $author$project$Main$GotRemoveMemberResult = F2(
	function (a, b) {
		return {$: 145, a: a, b: b};
	});
var $author$project$Main$submitRemoveMember = F2(
	function (nodeId, headId) {
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(
					$elm$json$Json$Encode$object(
						_List_fromArray(
							[
								_Utils_Tuple2(
								'node_id',
								$elm$json$Json$Encode$int(nodeId)),
								_Utils_Tuple2(
								'head_id',
								$elm$json$Json$Encode$string(headId))
							]))),
				f: A2(
					$author$project$Main$expectJsonWithError,
					$author$project$Main$GotRemoveMemberResult(nodeId),
					$author$project$Main$clusterStatusDecoder),
				h: '/api/cluster/remove-member'
			});
	});
var $author$project$Main$GotRfReplanResult = F2(
	function (a, b) {
		return {$: 122, a: a, b: b};
	});
var $author$project$Main$submitRfReplan = function (force) {
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(
				$elm$json$Json$Encode$object(
					_List_fromArray(
						[
							_Utils_Tuple2(
							'force',
							$elm$json$Json$Encode$bool(force))
						]))),
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotRfReplanResult(force),
				A2($elm$json$Json$Decode$field, 'plan', $author$project$Main$rfPlanDecoder)),
			h: '/api/rf/replan'
		});
};
var $author$project$Main$GotRollbackResult = F2(
	function (a, b) {
		return {$: 42, a: a, b: b};
	});
var $author$project$Main$generationResponseDecoder = $elm$json$Json$Decode$oneOf(
	_List_fromArray(
		[
			A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int),
			A2($elm$json$Json$Decode$field, 'gen', $elm$json$Json$Decode$int)
		]));
var $author$project$Main$submitRollback = function (gen) {
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(
				$elm$json$Json$Encode$object(
					_List_fromArray(
						[
							_Utils_Tuple2(
							'generation',
							$elm$json$Json$Encode$int(gen))
						]))),
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotRollbackResult(gen),
				$author$project$Main$generationResponseDecoder),
			h: '/api/intent/rollback'
		});
};
var $author$project$Main$GotSaveNetworkResult = function (a) {
	return {$: 95, a: a};
};
var $author$project$Main$encodeNullableRaw = function (raw) {
	return $elm$core$String$isEmpty(raw) ? $elm$json$Json$Encode$null : $elm$json$Json$Encode$string(raw);
};
var $elm$core$Tuple$pair = F2(
	function (a, b) {
		return _Utils_Tuple2(a, b);
	});
var $author$project$Main$submitSaveNetwork = function (f) {
	var kind = $author$project$Main$normalizeNetworkKind(f.y);
	var isPsk = $author$project$Main$isPskSecurity(f.g);
	var isEnt = $author$project$Main$isEnterpriseSecurity(f.g);
	var radiusPortVal = isEnt ? $elm$json$Json$Encode$int(
		A2(
			$elm$core$Maybe$withDefault,
			1812,
			$elm$core$String$toInt(
				$elm$core$String$trim(f.M)))) : $elm$json$Json$Encode$null;
	var decoder = A3(
		$elm$json$Json$Decode$map2,
		$elm$core$Tuple$pair,
		A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int),
		A3(
			$author$project$Main$defaultField,
			'name',
			$elm$core$String$trim(f.d),
			$elm$json$Json$Decode$string));
	var body = $elm$json$Json$Encode$object(
		_List_fromArray(
			[
				_Utils_Tuple2(
				'original_name',
				A2(
					$elm$core$Maybe$withDefault,
					$elm$json$Json$Encode$null,
					A2($elm$core$Maybe$map, $elm$json$Json$Encode$string, f.aT))),
				_Utils_Tuple2(
				'name',
				$elm$json$Json$Encode$string(
					$elm$core$String$trim(f.d))),
				_Utils_Tuple2(
				'kind',
				$elm$json$Json$Encode$string(kind)),
				_Utils_Tuple2(
				'internet',
				$elm$json$Json$Encode$bool(f.n)),
				_Utils_Tuple2(
				'mdns_reflect',
				$elm$json$Json$Encode$bool(
					(kind === 'guest') ? false : f.w)),
				_Utils_Tuple2(
				'allow_from_main',
				$elm$json$Json$Encode$bool(f.v)),
				_Utils_Tuple2(
				'security',
				$elm$json$Json$Encode$string(f.g)),
				_Utils_Tuple2(
				'passphrase',
				isPsk ? $author$project$Main$encodeNullableRaw(f.o) : $elm$json$Json$Encode$null),
				_Utils_Tuple2(
				'radius_server',
				isEnt ? $author$project$Main$encodeNullableTrimmed(f.as) : $elm$json$Json$Encode$null),
				_Utils_Tuple2('radius_port', radiusPortVal),
				_Utils_Tuple2(
				'radius_secret',
				isEnt ? $author$project$Main$encodeNullableRaw(f.ar) : $elm$json$Json$Encode$null),
				_Utils_Tuple2(
				'txpower',
				$elm$json$Json$Encode$string(f.af)),
				_Utils_Tuple2(
				'txpower_dbm',
				A2(
					$elm$core$Maybe$withDefault,
					$elm$json$Json$Encode$null,
					A2(
						$elm$core$Maybe$map,
						$elm$json$Json$Encode$int,
						$elm$core$String$toInt(
							$elm$core$String$trim(f.D))))),
				_Utils_Tuple2(
				'vlan',
				A2(
					$elm$core$Maybe$withDefault,
					$elm$json$Json$Encode$null,
					A2(
						$elm$core$Maybe$map,
						$elm$json$Json$Encode$int,
						$elm$core$String$toInt(
							$elm$core$String$trim(f.Q))))),
				_Utils_Tuple2(
				'bands',
				A2($elm$json$Json$Encode$list, $elm$json$Json$Encode$string, f.A)),
				_Utils_Tuple2(
				'isolate',
				$elm$json$Json$Encode$bool(f.s))
			]));
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(body),
			f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotSaveNetworkResult, decoder),
			h: '/api/networks'
		});
};
var $author$project$Main$GotSetupResult = function (a) {
	return {$: 36, a: a};
};
var $author$project$Main$submitSetup = function (sf) {
	var body = $elm$json$Json$Encode$object(
		_List_fromArray(
			[
				_Utils_Tuple2(
				'router_name',
				$author$project$Main$encodeNullableTrimmed(sf.bx)),
				_Utils_Tuple2(
				'site_name',
				$author$project$Main$encodeNullableTrimmed(sf.bA)),
				_Utils_Tuple2(
				'country',
				$author$project$Main$encodeNullableTrimmed(sf.bq)),
				_Utils_Tuple2(
				'lan_cidr',
				$author$project$Main$encodeNullableTrimmed(sf.aR)),
				_Utils_Tuple2(
				'wan_port',
				$author$project$Main$encodeNullableTrimmed(sf.ag)),
				_Utils_Tuple2(
				'ap_ssid',
				$elm$json$Json$Encode$string(
					$elm$core$String$trim(sf.aL))),
				_Utils_Tuple2(
				'ap_passphrase',
				$elm$json$Json$Encode$string(sf.a0)),
				_Utils_Tuple2(
				'ap_security',
				$elm$json$Json$Encode$string(sf.bk)),
				_Utils_Tuple2(
				'cellular_device',
				$author$project$Main$encodeNullableTrimmed(sf.bo)),
				_Utils_Tuple2(
				'cellular_apn',
				$author$project$Main$encodeNullableTrimmed(sf.bn)),
				_Utils_Tuple2(
				'tailscale_enabled',
				$elm$json$Json$Encode$bool(sf.P)),
				_Utils_Tuple2(
				'tailscale_auth_key',
				sf.P ? $author$project$Main$encodeNullableTrimmed(sf.bc) : $elm$json$Json$Encode$null),
				_Utils_Tuple2(
				'tailscale_exit_node',
				$elm$json$Json$Encode$bool(sf.P && sf.bd)),
				_Utils_Tuple2(
				'tailscale_accept_routes',
				sf.P ? $elm$json$Json$Encode$bool(sf.bb) : $elm$json$Json$Encode$null),
				_Utils_Tuple2(
				'tailscale_ssh',
				$elm$json$Json$Encode$bool(sf.P && sf.be)),
				_Utils_Tuple2(
				'tailscale_domain',
				sf.P ? $author$project$Main$encodeNullableTrimmed(sf.bD) : $elm$json$Json$Encode$null)
			]));
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(body),
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotSetupResult,
				A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
			h: '/api/setup'
		});
};
var $author$project$Main$GotStartUpgradeResult = function (a) {
	return {$: 129, a: a};
};
var $author$project$Main$submitStartUpgrade = function (uf) {
	var pkgs = A2(
		$elm$core$List$filter,
		A2($elm$core$Basics$composeL, $elm$core$Basics$not, $elm$core$String$isEmpty),
		A2(
			$elm$core$List$map,
			$elm$core$String$trim,
			A2($elm$core$String$split, ',', uf.bw)));
	var body = $elm$json$Json$Encode$object(
		_List_fromArray(
			[
				_Utils_Tuple2(
				'target_release',
				$elm$json$Json$Encode$string(
					$elm$core$String$trim(uf.au))),
				_Utils_Tuple2(
				'asu_url',
				$author$project$Main$encodeNullableTrimmed(uf.bl)),
				_Utils_Tuple2(
				'packages',
				A2($elm$json$Json$Encode$list, $elm$json$Json$Encode$string, pkgs))
			]));
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(body),
			f: A2($author$project$Main$expectJsonWithError, $author$project$Main$GotStartUpgradeResult, $author$project$Main$upgradeRunDecoder),
			h: '/api/upgrades/start'
		});
};
var $author$project$Main$GotStepDownResult = function (a) {
	return {$: 140, a: a};
};
var $author$project$Main$submitStepDown = $elm$http$Http$post(
	{
		j: $elm$http$Http$emptyBody,
		f: A2(
			$author$project$Main$expectJsonWithError,
			$author$project$Main$GotStepDownResult,
			$elm$json$Json$Decode$succeed(0)),
		h: '/api/cluster/step-down'
	});
var $author$project$Main$GotTailscaleUpdateResult = F2(
	function (a, b) {
		return {$: 67, a: a, b: b};
	});
var $author$project$Main$submitTailscale = function (tf) {
	var body = $elm$json$Json$Encode$object(
		_List_fromArray(
			[
				_Utils_Tuple2(
				'enabled',
				$elm$json$Json$Encode$bool(tf.e)),
				_Utils_Tuple2(
				'auth_key',
				(tf.e && (!tf.Z)) ? $author$project$Main$encodeNullableTrimmed(tf.ai) : $elm$json$Json$Encode$null),
				_Utils_Tuple2(
				'clear_auth_key',
				$elm$json$Json$Encode$bool(tf.e && tf.Z)),
				_Utils_Tuple2(
				'advertise_exit_node',
				$elm$json$Json$Encode$bool(tf.e && tf.aN)),
				_Utils_Tuple2(
				'accept_routes',
				tf.e ? $elm$json$Json$Encode$bool(tf.ah) : $elm$json$Json$Encode$bool(true)),
				_Utils_Tuple2(
				'ssh',
				$elm$json$Json$Encode$bool(tf.e && tf.at)),
				_Utils_Tuple2(
				'tailnet_domain',
				tf.e ? $author$project$Main$encodeNullableTrimmed(tf.a5) : $elm$json$Json$Encode$null)
			]));
	return $elm$http$Http$post(
		{
			j: $elm$http$Http$jsonBody(body),
			f: A2(
				$author$project$Main$expectJsonWithError,
				$author$project$Main$GotTailscaleUpdateResult(tf.e),
				A2($elm$json$Json$Decode$field, 'generation', $elm$json$Json$Decode$int)),
			h: '/api/tailscale'
		});
};
var $author$project$Main$submitWireAction = F3(
	function (url, wireId, tagger) {
		return $elm$http$Http$post(
			{
				j: $elm$http$Http$jsonBody(
					$elm$json$Json$Encode$object(
						_List_fromArray(
							[
								_Utils_Tuple2(
								'wire_id',
								$elm$json$Json$Encode$string(wireId))
							]))),
				f: A2(
					$author$project$Main$expectJsonWithError,
					tagger,
					A2($author$project$Main$optionalField, 'wires_version', $elm$json$Json$Decode$int)),
				h: url
			});
	});
var $elm$core$List$head = function (list) {
	if (list.b) {
		var x = list.a;
		var xs = list.b;
		return $elm$core$Maybe$Just(x);
	} else {
		return $elm$core$Maybe$Nothing;
	}
};
var $author$project$Main$activeSite = function (snap) {
	return $elm$core$List$head(snap.cf);
};
var $elm$core$List$append = F2(
	function (xs, ys) {
		if (!ys.b) {
			return xs;
		} else {
			return A3($elm$core$List$foldr, $elm$core$List$cons, ys, xs);
		}
	});
var $elm$core$List$concat = function (lists) {
	return A3($elm$core$List$foldr, $elm$core$List$append, _List_Nil, lists);
};
var $elm$core$List$concatMap = F2(
	function (f, list) {
		return $elm$core$List$concat(
			A2($elm$core$List$map, f, list));
	});
var $author$project$Main$allWires = function (snap) {
	return A2(
		$elm$core$List$concatMap,
		function ($) {
			return $.F;
		},
		snap.cf);
};
var $author$project$Main$findWire = F2(
	function (wireId, wires) {
		var _v0 = A2(
			$elm$core$List$filter,
			function (w) {
				return _Utils_eq(w.c, wireId);
			},
			wires);
		if (_v0.b) {
			var match = _v0.a;
			return $elm$core$Maybe$Just(match);
		} else {
			return $elm$core$List$head(wires);
		}
	});
var $author$project$Main$hydrateCellularForm = function (maybeWire) {
	var _v0 = A2(
		$elm$core$Maybe$andThen,
		function ($) {
			return $.cD;
		},
		maybeWire);
	if (_v0.$ === 1) {
		return $author$project$Main$initialCellularForm;
	} else {
		var cell = _v0.a;
		return {
			ay: A2($elm$core$Maybe$withDefault, '', cell.ay),
			aa: cell.aa,
			e: true,
			ap: A2(
				$elm$core$Maybe$withDefault,
				'',
				A2($elm$core$Maybe$map, $elm$core$String$fromInt, cell.ap)),
			aE: A2(
				$elm$core$Maybe$withDefault,
				'',
				A2($elm$core$Maybe$map, $elm$core$String$fromInt, cell.aE))
		};
	}
};
var $author$project$Main$hydrateTailscaleForm = function (maybeSite) {
	var _v0 = A2(
		$elm$core$Maybe$andThen,
		function ($) {
			return $.ck;
		},
		maybeSite);
	if (_v0.$ === 1) {
		return $author$project$Main$initialTailscaleForm;
	} else {
		var cfg = _v0.a;
		return {
			ah: cfg.ah,
			ai: '',
			Z: false,
			a5: A2($elm$core$Maybe$withDefault, '', cfg.dC),
			e: cfg.e,
			aN: cfg.cq,
			at: cfg.at
		};
	}
};
var $author$project$Main$syncForms = F3(
	function (syncMode, snap, model) {
		var wires = $author$project$Main$allWires(snap);
		var site = $author$project$Main$activeSite(snap);
		var selectedWire = function () {
			if ((!$elm$core$String$isEmpty(model.p)) && A2(
				$elm$core$List$any,
				function (w) {
					return _Utils_eq(w.c, model.p);
				},
				wires)) {
				return model.p;
			} else {
				var _v2 = $elm$core$List$head(snap.a4);
				if (!_v2.$) {
					var wid = _v2.a;
					return wid;
				} else {
					return A2(
						$elm$core$Maybe$withDefault,
						'',
						A2(
							$elm$core$Maybe$map,
							function ($) {
								return $.c;
							},
							$elm$core$List$head(wires)));
				}
			}
		}();
		var targetWire = A2($author$project$Main$findWire, selectedWire, wires);
		var nextTs = function () {
			switch (syncMode) {
				case 1:
					return $author$project$Main$hydrateTailscaleForm(site);
				case 2:
					return $author$project$Main$hydrateTailscaleForm(site);
				default:
					return model.X;
			}
		}();
		var nextCell = function () {
			switch (syncMode) {
				case 1:
					return $author$project$Main$hydrateCellularForm(targetWire);
				case 3:
					return $author$project$Main$hydrateCellularForm(targetWire);
				default:
					return model.am;
			}
		}();
		return _Utils_update(
			model,
			{am: nextCell, p: selectedWire, X: nextTs});
	});
var $author$project$Main$updateAddMember = F2(
	function (fn, model) {
		return _Utils_update(
			model,
			{
				ax: fn(model.ax)
			});
	});
var $author$project$Main$updateCell = F2(
	function (fn, model) {
		return _Utils_update(
			model,
			{
				am: fn(model.am)
			});
	});
var $author$project$Main$updateJoin = F2(
	function (fn, model) {
		return _Utils_update(
			model,
			{
				K: fn(model.K)
			});
	});
var $author$project$Main$updateNetworkForm = F2(
	function (fn, model) {
		return _Utils_update(
			model,
			{
				W: A2($elm$core$Maybe$map, fn, model.W)
			});
	});
var $author$project$Main$updateSetup = F2(
	function (fn, model) {
		return _Utils_update(
			model,
			{
				aH: fn(model.aH)
			});
	});
var $author$project$Main$updateTs = F2(
	function (fn, model) {
		return _Utils_update(
			model,
			{
				X: fn(model.X)
			});
	});
var $author$project$Main$updateUpgradeForm = F2(
	function (fn, model) {
		return _Utils_update(
			model,
			{
				aK: fn(model.aK)
			});
	});
var $elm$core$Basics$ge = _Utils_ge;
var $author$project$Main$validRange = F3(
	function (lo, hi, raw) {
		var _v0 = $elm$core$String$toInt(raw);
		if (!_v0.$) {
			var n = _v0.a;
			return (_Utils_cmp(n, lo) > -1) && (_Utils_cmp(n, hi) < 1);
		} else {
			return false;
		}
	});
var $author$project$Main$validPort = A2($author$project$Main$validRange, 1, 65535);
var $author$project$Main$validateNetworkForm = function (f) {
	var vlanTrimmed = $elm$core$String$trim(f.Q);
	var radServer = $elm$core$String$trim(f.as);
	var radPortTrimmed = $elm$core$String$trim(f.M);
	var passLen = $elm$core$String$length(f.o);
	var name = $elm$core$String$trim(f.d);
	var isEditing = !_Utils_eq(f.aT, $elm$core$Maybe$Nothing);
	var dbmTrimmed = $elm$core$String$trim(f.D);
	return $elm$core$String$isEmpty(name) ? $elm$core$Result$Err('Network name (SSID) is required.') : (($elm$core$String$length(name) > 32) ? $elm$core$Result$Err('Network name (SSID) must be 32 characters or fewer.') : (($author$project$Main$isPskSecurity(f.g) && ((!passLen) && (!(isEditing && f.aA)))) ? $elm$core$Result$Err('Password is required (8–63 characters).') : (($author$project$Main$isPskSecurity(f.g) && ((passLen > 0) && ((passLen < 8) || (passLen > 63)))) ? $elm$core$Result$Err('Password must be 8–63 characters.') : (($author$project$Main$isEnterpriseSecurity(f.g) && $elm$core$String$isEmpty(radServer)) ? $elm$core$Result$Err('RADIUS server is required for Enterprise security.') : (($author$project$Main$isEnterpriseSecurity(f.g) && ((!$elm$core$String$isEmpty(radPortTrimmed)) && (!$author$project$Main$validPort(radPortTrimmed)))) ? $elm$core$Result$Err('RADIUS port must be between 1 and 65535.') : (($author$project$Main$isEnterpriseSecurity(f.g) && ($elm$core$String$isEmpty(f.ar) && (!(isEditing && f.aB)))) ? $elm$core$Result$Err('RADIUS secret is required for Enterprise security.') : (((!$elm$core$String$isEmpty(dbmTrimmed)) && (!A3($author$project$Main$validRange, 1, 30, dbmTrimmed))) ? $elm$core$Result$Err('Exact power (dBm) must be between 1 and 30.') : (((!$elm$core$String$isEmpty(vlanTrimmed)) && (!A3($author$project$Main$validRange, 2, 4094, vlanTrimmed))) ? $elm$core$Result$Err('VLAN ID must be between 2 and 4094.') : $elm$core$Result$Ok(0)))))))));
};
var $author$project$Main$update = F2(
	function (msg, model) {
		switch (msg.$) {
			case 0:
				return _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
			case 1:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{b: $elm$core$Maybe$Nothing}),
					$elm$core$Platform$Cmd$none);
			case 2:
				var tab = msg.a;
				var nextModel = _Utils_update(
					model,
					{S: tab, U: $elm$core$Maybe$Nothing, H: $elm$core$Maybe$Nothing, _: $elm$core$Maybe$Nothing, an: $elm$core$Maybe$Nothing});
				var _v1 = A2($author$project$Main$loadTabData, tab, nextModel);
				var refreshedModel = _v1.a;
				var cmd = _v1.b;
				return _Utils_Tuple2(refreshedModel, cmd);
			case 3:
				var nextExpert = !model.k;
				var nextTab = ((!nextExpert) && $author$project$Main$isExpertOnlyTab(model.S)) ? 0 : model.S;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{S: nextTab, U: $elm$core$Maybe$Nothing, H: $elm$core$Maybe$Nothing, _: $elm$core$Maybe$Nothing, an: $elm$core$Maybe$Nothing, k: nextExpert}),
					$elm$core$Platform$Cmd$none);
			case 4:
				var nextModel = _Utils_update(
					model,
					{S: 5, U: $elm$core$Maybe$Nothing, H: $elm$core$Maybe$Nothing, _: $elm$core$Maybe$Nothing, an: $elm$core$Maybe$Nothing, k: true});
				return A2($author$project$Main$loadTabData, 5, nextModel);
			case 5:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{b: $elm$core$Maybe$Nothing, a: model.a + 1, ae: $author$project$Main$Loading}),
					$author$project$Main$fetchStatus(1));
			case 6:
				var wireId = msg.a;
				var nextBase = _Utils_update(
					model,
					{a: model.a + 1, p: wireId, av: $author$project$Main$Loading});
				var synced = function () {
					var _v2 = model.ae;
					if (_v2.$ === 2) {
						var snap = _v2.a;
						return A3($author$project$Main$syncForms, 1, snap, nextBase);
					} else {
						return nextBase;
					}
				}();
				return _Utils_Tuple2(
					synced,
					$author$project$Main$fetchTailscale(wireId));
			case 7:
				var syncMode = msg.a;
				var result = msg.b;
				var decModel = $author$project$Main$decInFlight(model);
				if (result.$ === 1) {
					var err = result.a;
					var nextStatus = function () {
						var _v4 = decModel.ae;
						if (_v4.$ === 2) {
							var s = _v4.a;
							return $author$project$Main$Loaded(s);
						} else {
							return $author$project$Main$Failed(
								A2($author$project$Main$formatApiError, 'Status', err));
						}
					}();
					return _Utils_Tuple2(
						_Utils_update(
							decModel,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Loading status', err))),
								ae: nextStatus
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var snap = result.a;
					var resetToSetup = _Utils_eq(snap.r, $elm$core$Maybe$Nothing);
					var enteringConfigured = (!decModel.bK) && (!_Utils_eq(snap.r, $elm$core$Maybe$Nothing));
					var base = _Utils_update(
						decModel,
						{
							bK: resetToSetup ? false : true,
							ae: $author$project$Main$Loaded(snap)
						});
					var synced = resetToSetup ? base : (enteringConfigured ? A3($author$project$Main$syncForms, 1, snap, base) : A3($author$project$Main$syncForms, syncMode, snap, base));
					var initialCmds = enteringConfigured ? _List_fromArray(
						[
							$author$project$Main$fetchIntentHistory,
							$author$project$Main$fetchTailscale(synced.p),
							$author$project$Main$fetchFabric,
							$author$project$Main$fetchNetworks,
							$author$project$Main$fetchAlerts(synced.N),
							$author$project$Main$fetchCluster
						]) : _List_Nil;
					var configuredModel = enteringConfigured ? _Utils_update(
						synced,
						{
							u: $author$project$Main$Loading,
							x: $author$project$Main$Loading,
							m: $author$project$Main$Loading,
							a: synced.a + $elm$core$List$length(initialCmds),
							ao: $author$project$Main$Loading,
							i: $author$project$Main$Loading,
							av: $author$project$Main$Loading
						}) : synced;
					return _Utils_Tuple2(
						configuredModel,
						$elm$core$Platform$Cmd$batch(initialCmds));
				}
			case 8:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var snap = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								i: $author$project$Main$Loaded(snap)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								i: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Wi-Fi networks', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 9:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var list = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								ao: $author$project$Main$Loaded(list)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								ao: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Intent history', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 10:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var live = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								av: $author$project$Main$Loaded(live)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								av: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Tailscale status', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 11:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var fab = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								m: $author$project$Main$Loaded(fab)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								m: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Fabric status', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 12:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var bh = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								ak: $author$project$Main$Loaded(bh)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								ak: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Backhaul status', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 13:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var rf = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								ad: $author$project$Main$Loaded(rf)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								ad: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'RF status', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 14:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var runs = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								E: $author$project$Main$Loaded(runs)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								E: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Upgrades', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 15:
				var result = msg.a;
				if (!result.$) {
					var runs = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							model,
							{
								E: $author$project$Main$Loaded(runs)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					return _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
				}
			case 16:
				var fetchedAll = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var items = result.a;
					var unacked = $elm$core$List$length(
						A2(
							$elm$core$List$filter,
							A2(
								$elm$core$Basics$composeL,
								$elm$core$Basics$not,
								function ($) {
									return $.bi;
								}),
							items));
					var nextCount = (fetchedAll || (!m.N)) ? unacked : m.R;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								R: nextCount,
								u: $author$project$Main$Loaded(items)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								u: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Alerts', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 17:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var payload = result.a;
					var unacked = $elm$core$List$length(
						A2(
							$elm$core$List$filter,
							A2(
								$elm$core$Basics$composeL,
								$elm$core$Basics$not,
								function ($) {
									return $.bi;
								}),
							payload.u));
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								R: unacked,
								O: $author$project$Main$Loaded(payload)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								O: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Telemetry', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 18:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var st = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								x: $author$project$Main$Loaded(st)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								x: $author$project$Main$Failed(
									A2($author$project$Main$formatApiError, 'Cluster status', err))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 19:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bx: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 20:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bA: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 21:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bq: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 22:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{aR: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 23:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{ag: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 24:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{aL: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 25:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{a0: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 26:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bk: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 27:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bo: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 28:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bn: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 29:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{P: !f.P});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 30:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bc: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 31:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bD: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 32:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bd: !f.bd});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 33:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{bb: !f.bb});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 34:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateSetup,
						function (f) {
							return _Utils_update(
								f,
								{be: !f.be});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 35:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Initializing router…')),
							a: model.a + 1
						}),
					$author$project$Main$submitSetup(model.aH));
			case 36:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Initialized router (gen ' + ($elm$core$String$fromInt(gen) + ').'))),
								a: m.a + 1,
								aH: function () {
									var sf = m.aH;
									return _Utils_update(
										sf,
										{a0: '', bc: ''});
								}()
							}),
						$author$project$Main$fetchStatus(1));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Setup', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 37:
				var cmds = _List_fromArray(
					[
						$author$project$Main$fetchStatus(0),
						$author$project$Main$fetchFabric,
						$author$project$Main$fetchNetworks,
						$author$project$Main$fetchIntentHistory,
						$author$project$Main$fetchTailscale(model.p)
					]);
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							a: model.a + $elm$core$List$length(cmds),
							av: $author$project$Main$Loading
						}),
					$elm$core$Platform$Cmd$batch(cmds));
			case 38:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{a: model.a + 1, ao: $author$project$Main$Loading}),
					$author$project$Main$fetchIntentHistory);
			case 39:
				var gen = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							an: $elm$core$Maybe$Just(gen)
						}),
					$elm$core$Platform$Cmd$none);
			case 40:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{an: $elm$core$Maybe$Nothing}),
					$elm$core$Platform$Cmd$none);
			case 41:
				var gen = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							an: $elm$core$Maybe$Nothing,
							b: $elm$core$Maybe$Just(
								A2(
									$author$project$Main$Feedback,
									2,
									'Rolling back to gen ' + ($elm$core$String$fromInt(gen) + '…'))),
							a: model.a + 1
						}),
					$author$project$Main$submitRollback(gen));
			case 42:
				var targetGen = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var newGen = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Rolled back to gen ' + ($elm$core$String$fromInt(targetGen) + (' (new gen ' + ($elm$core$String$fromInt(newGen) + ').'))))),
								a: m.a + 2
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchStatus(1),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Rollback', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 43:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Scanning nearby Wi-Fi networks…')),
							a: model.a + 1
						}),
					$author$project$Main$scanWifi(model.p));
			case 44:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var nets = result.a;
					var suffix = ($elm$core$List$length(nets) === 1) ? '' : 's';
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Found ' + ($elm$core$String$fromInt(
											$elm$core$List$length(nets)) + (' network' + (suffix + '.'))))),
								bP: $elm$core$Maybe$Just(nets)
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Wi-Fi scan', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 45:
				var net = msg.a;
				var key = $author$project$Main$networkKey(net);
				var jf = model.K;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							K: _Utils_update(
								jf,
								{
									Y: net.Y,
									T: A2($elm$core$Maybe$withDefault, '', net.T),
									o: '',
									g: net.g,
									bQ: key,
									C: net.C
								})
						}),
					$elm$core$Platform$Cmd$none);
			case 46:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateJoin,
						function (f) {
							return _Utils_update(
								f,
								{C: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 47:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateJoin,
						function (f) {
							return _Utils_update(
								f,
								{Y: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 48:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateJoin,
						function (f) {
							return _Utils_update(
								f,
								{
									o: (v === 'none') ? '' : f.o,
									g: v
								});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 49:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateJoin,
						function (f) {
							return _Utils_update(
								f,
								{o: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 50:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateJoin,
						function (f) {
							return _Utils_update(
								f,
								{T: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 51:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateJoin,
						function (f) {
							return _Utils_update(
								f,
								{aI: !f.aI});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 52:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateJoin,
						function (f) {
							return _Utils_update(
								f,
								{al: !f.al});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 53:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{K: $author$project$Main$initialJoinForm}),
					$elm$core$Platform$Cmd$none);
			case 54:
				var ssid = $elm$core$String$trim(model.K.C);
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Joining ' + (ssid + '…'))),
							a: model.a + 1
						}),
					A2($author$project$Main$submitJoinWifi, model.p, model.K));
			case 55:
				var ssid = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Applied ' + (ssid + (' (gen ' + ($elm$core$String$fromInt(gen) + ').'))))),
								a: m.a + 2,
								K: function () {
									var jf = m.K;
									return _Utils_update(
										jf,
										{o: ''});
								}()
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Join Wi-Fi', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 56:
				var wireId = msg.a;
				var name = msg.b;
				var enabled = msg.c;
				var verb = enabled ? 'Enabling' : 'Disabling';
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, verb + ' captive portal mode…')),
							a: model.a + 1
						}),
					A3($author$project$Main$submitCaptivePortal, wireId, name, enabled));
			case 57:
				var enabled = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					var stateText = enabled ? 'enabled' : 'disabled';
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Captive portal mode ' + (stateText + (' (gen ' + ($elm$core$String$fromInt(gen) + ').'))))),
								a: m.a + 2
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Captive portal toggle', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 58:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{a: model.a + 1, av: $author$project$Main$Loading}),
					$author$project$Main$fetchTailscale(model.p));
			case 59:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateTs,
						function (f) {
							return _Utils_update(
								f,
								{e: !f.e});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 60:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateTs,
						function (f) {
							return _Utils_update(
								f,
								{ai: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 61:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateTs,
						function (f) {
							return _Utils_update(
								f,
								{a5: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 62:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateTs,
						function (f) {
							return _Utils_update(
								f,
								{aN: !f.aN});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 63:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateTs,
						function (f) {
							return _Utils_update(
								f,
								{ah: !f.ah});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 64:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateTs,
						function (f) {
							return _Utils_update(
								f,
								{at: !f.at});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 65:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateTs,
						function (f) {
							var nextClear = !f.Z;
							return _Utils_update(
								f,
								{
									ai: nextClear ? '' : f.ai,
									Z: nextClear
								});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 66:
				var msgText = model.X.e ? 'Applying Tailscale settings…' : 'Disabling Tailscale…';
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, msgText)),
							a: model.a + 1
						}),
					$author$project$Main$submitTailscale(model.X));
			case 67:
				var enabled = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					var labelText = enabled ? 'updated' : 'disabled';
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Tailscale ' + (labelText + (' (gen ' + ($elm$core$String$fromInt(gen) + ').'))))),
								a: m.a + 3,
								X: function () {
									var tf = m.X;
									return _Utils_update(
										tf,
										{ai: '', Z: false});
								}()
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchStatus(2),
									$author$project$Main$fetchTailscale(m.p),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Tailscale update', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 68:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateCell,
						function (f) {
							return _Utils_update(
								f,
								{e: !f.e});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 69:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateCell,
						function (f) {
							return _Utils_update(
								f,
								{aa: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 70:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateCell,
						function (f) {
							return _Utils_update(
								f,
								{ay: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 71:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateCell,
						function (f) {
							return _Utils_update(
								f,
								{aE: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 72:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateCell,
						function (f) {
							return _Utils_update(
								f,
								{ap: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 73:
				var msgText = model.am.e ? 'Applying cellular uplink…' : 'Removing cellular uplink…';
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, msgText)),
							a: model.a + 1
						}),
					A2($author$project$Main$submitCellular, model.p, model.am));
			case 74:
				var enabled = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					var verb = enabled ? 'updated' : 'removed';
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Cellular uplink ' + (verb + (' (gen ' + ($elm$core$String$fromInt(gen) + ').'))))),
								a: m.a + 2
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchStatus(3),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Cellular update', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 75:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							a: model.a + 1,
							i: $author$project$Main$keepLoadedOrLoading(model.i)
						}),
					$author$project$Main$fetchNetworks);
			case 76:
				var kind = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							U: $elm$core$Maybe$Nothing,
							W: $elm$core$Maybe$Just(
								$author$project$Main$networkFormForKind(kind))
						}),
					$elm$core$Platform$Cmd$none);
			case 77:
				var net = msg.a;
				var radPort = function () {
					var _v23 = net.M;
					if (!_v23.$) {
						var p = _v23.a;
						return $elm$core$String$fromInt(p);
					} else {
						return $author$project$Main$isEnterpriseSecurity(net.g) ? '1812' : '';
					}
				}();
				var preset = A2(
					$elm$core$List$member,
					net.af,
					_List_fromArray(
						['auto', 'low', 'medium', 'high'])) ? net.af : 'auto';
				var kind = $author$project$Main$normalizeNetworkKind(net.y);
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							U: $elm$core$Maybe$Nothing,
							W: $elm$core$Maybe$Just(
								{
									v: net.v,
									A: net.A,
									aA: net.aA,
									aB: net.aB,
									n: net.n,
									s: net.s,
									y: kind,
									w: (kind === 'guest') ? false : net.w,
									d: net.d,
									aT: $elm$core$Maybe$Just(net.d),
									o: '',
									M: radPort,
									ar: '',
									as: A2($elm$core$Maybe$withDefault, '', net.as),
									g: net.g,
									af: preset,
									D: A2(
										$elm$core$Maybe$withDefault,
										'',
										A2($elm$core$Maybe$map, $elm$core$String$fromInt, net.D)),
									Q: (net.Q > 0) ? $elm$core$String$fromInt(net.Q) : ''
								})
						}),
					$elm$core$Platform$Cmd$none);
			case 78:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{W: $elm$core$Maybe$Nothing}),
					$elm$core$Platform$Cmd$none);
			case 79:
				var rawKind = msg.a;
				var nextKind = $author$project$Main$normalizeNetworkKind(rawKind);
				var policy = $author$project$Main$defaultPolicyForKind(nextKind);
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_eq(f.y, nextKind) ? f : _Utils_update(
								f,
								{v: policy.v, n: policy.n, s: policy.s, y: nextKind, w: policy.w});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 80:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{d: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 81:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{
									o: $author$project$Main$isPskSecurity(v) ? f.o : '',
									M: ($author$project$Main$isEnterpriseSecurity(v) && $elm$core$String$isEmpty(
										$elm$core$String$trim(f.M))) ? '1812' : f.M,
									ar: $author$project$Main$isEnterpriseSecurity(v) ? f.ar : '',
									g: v
								});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 82:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{o: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 83:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{as: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 84:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{M: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 85:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{ar: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 86:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{af: v, D: ''});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 87:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{D: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 88:
				var band = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							var nextBands = A2($elm$core$List$member, band, f.A) ? A2(
								$elm$core$List$filter,
								function (b) {
									return !_Utils_eq(b, band);
								},
								f.A) : A2(
								$elm$core$List$filter,
								function (b) {
									return _Utils_eq(b, band) || A2($elm$core$List$member, b, f.A);
								},
								_List_fromArray(
									['2g', '5g', '6g']));
							return _Utils_update(
								f,
								{A: nextBands});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 89:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{Q: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 90:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{s: !f.s});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 91:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{n: !f.n});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 92:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{
									w: ($author$project$Main$normalizeNetworkKind(f.y) === 'guest') ? false : (!f.w)
								});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 93:
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateNetworkForm,
						function (f) {
							return _Utils_update(
								f,
								{v: !f.v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 94:
				var _v24 = model.W;
				if (_v24.$ === 1) {
					return _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
				} else {
					var form = _v24.a;
					var _v25 = $author$project$Main$validateNetworkForm(form);
					if (_v25.$ === 1) {
						var errMsg = _v25.a;
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									b: $elm$core$Maybe$Just(
										A2($author$project$Main$Feedback, 1, errMsg))
								}),
							$elm$core$Platform$Cmd$none);
					} else {
						return _Utils_Tuple2(
							_Utils_update(
								model,
								{
									b: $elm$core$Maybe$Just(
										A2(
											$author$project$Main$Feedback,
											2,
											'Saving Wi-Fi network ' + ($elm$core$String$trim(form.d) + '…'))),
									a: model.a + 1
								}),
							$author$project$Main$submitSaveNetwork(form));
					}
				}
			case 95:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var _v27 = result.a;
					var gen = _v27.a;
					var savedName = _v27.b;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Saved Wi-Fi network ' + (savedName + (' (gen ' + ($elm$core$String$fromInt(gen) + ').'))))),
								a: m.a + 3,
								W: $elm$core$Maybe$Nothing
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchNetworks,
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Save Wi-Fi network', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 96:
				var netName = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							U: $elm$core$Maybe$Just(netName)
						}),
					$elm$core$Platform$Cmd$none);
			case 97:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{U: $elm$core$Maybe$Nothing}),
					$elm$core$Platform$Cmd$none);
			case 98:
				var netName = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							U: $elm$core$Maybe$Nothing,
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Deleting Wi-Fi network ' + (netName + '…'))),
							a: model.a + 1
						}),
					$author$project$Main$submitDeleteNetwork(netName));
			case 99:
				var netName = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Deleted Wi-Fi network ' + (netName + (' (gen ' + ($elm$core$String$fromInt(gen) + ').'))))),
								a: m.a + 3
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchNetworks,
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Delete Wi-Fi network', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 100:
				var wireId = msg.a;
				var portName = msg.b;
				var chosen = msg.c;
				var trimmed = $elm$core$String$trim(chosen);
				var maybeNet = $elm$core$String$isEmpty(trimmed) ? $elm$core$Maybe$Nothing : $elm$core$Maybe$Just(trimmed);
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2(
									$author$project$Main$Feedback,
									2,
									function () {
										if (!maybeNet.$) {
											var n = maybeNet.a;
											return 'Assigning ' + (portName + (' to ' + (n + '…')));
										} else {
											return 'Clearing assignment for ' + (portName + '…');
										}
									}())),
							a: model.a + 1
						}),
					A3($author$project$Main$submitAssignNetworkPort, wireId, portName, maybeNet));
			case 101:
				var wireId = msg.a;
				var v = msg.b;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							aD: A3($elm$core$Dict$insert, wireId, v, model.aD)
						}),
					$elm$core$Platform$Cmd$none);
			case 102:
				var wireId = msg.a;
				var v = msg.b;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							a7: A3($elm$core$Dict$insert, wireId, v, model.a7)
						}),
					$elm$core$Platform$Cmd$none);
			case 103:
				var wireId = msg.a;
				var portName = $elm$core$String$trim(
					A2(
						$elm$core$Maybe$withDefault,
						'',
						A2($elm$core$Dict$get, wireId, model.aD)));
				var chosen = $elm$core$String$trim(
					A2(
						$elm$core$Maybe$withDefault,
						'',
						A2($elm$core$Dict$get, wireId, model.a7)));
				var maybeNet = $elm$core$String$isEmpty(chosen) ? $elm$core$Maybe$Nothing : $elm$core$Maybe$Just(chosen);
				return $elm$core$String$isEmpty(portName) ? _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 1, 'Port name is required.'))
						}),
					$elm$core$Platform$Cmd$none) : _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Updating port ' + (portName + '…'))),
							a: model.a + 1
						}),
					A3($author$project$Main$submitAssignNetworkPort, wireId, portName, maybeNet));
			case 104:
				var wireId = msg.a;
				var portName = msg.b;
				var maybeNet = msg.c;
				var result = msg.d;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					var msgText = function () {
						if (!maybeNet.$) {
							var n = maybeNet.a;
							return 'Assigned ' + (portName + (' to ' + (n + (' (gen ' + ($elm$core$String$fromInt(gen) + ').')))));
						} else {
							return 'Cleared port ' + (portName + (' assignment (gen ' + ($elm$core$String$fromInt(gen) + ').')));
						}
					}();
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, msgText)),
								a: m.a + 3,
								aD: A2($elm$core$Dict$remove, wireId, m.aD)
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchNetworks,
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Assign port', err))),
								a: m.a + 1
							}),
						$author$project$Main$fetchNetworks);
				}
			case 105:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							ak: function () {
								var _v32 = model.ak;
								if (_v32.$ === 2) {
									var b = _v32.a;
									return $author$project$Main$Loaded(b);
								} else {
									return $author$project$Main$Loading;
								}
							}(),
							m: function () {
								var _v33 = model.m;
								if (_v33.$ === 2) {
									var f = _v33.a;
									return $author$project$Main$Loaded(f);
								} else {
									return $author$project$Main$Loading;
								}
							}(),
							a: model.a + 2
						}),
					$elm$core$Platform$Cmd$batch(
						_List_fromArray(
							[$author$project$Main$fetchFabric, $author$project$Main$fetchBackhaul])));
			case 106:
				var wireId = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Approving WIRE ' + (wireId + '…'))),
							a: model.a + 1
						}),
					A3(
						$author$project$Main$submitWireAction,
						'/api/wires/approve',
						wireId,
						$author$project$Main$GotApproveWireResult(wireId)));
			case 107:
				var wireId = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var maybeVer = result.a;
					var verSuffix = function () {
						if (!maybeVer.$) {
							var v = maybeVer.a;
							return ' (wires v' + ($elm$core$String$fromInt(v) + ')');
						} else {
							return '';
						}
					}();
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, 'Approved WIRE ' + (wireId + (verSuffix + '.')))),
								a: m.a + 3
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchFabric,
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchNetworks
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Approve WIRE', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 108:
				var wireId = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							G: $elm$core$Maybe$Nothing,
							_: $elm$core$Maybe$Just(wireId)
						}),
					$elm$core$Platform$Cmd$none);
			case 109:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{_: $elm$core$Maybe$Nothing}),
					$elm$core$Platform$Cmd$none);
			case 110:
				var wireId = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							_: $elm$core$Maybe$Nothing,
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Revoking WIRE ' + (wireId + '…'))),
							a: model.a + 1
						}),
					A3(
						$author$project$Main$submitWireAction,
						'/api/wires/revoke',
						wireId,
						$author$project$Main$GotRevokeWireResult(wireId)));
			case 111:
				var wireId = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var maybeVer = result.a;
					var verSuffix = function () {
						if (!maybeVer.$) {
							var v = maybeVer.a;
							return ' (wires v' + ($elm$core$String$fromInt(v) + ')');
						} else {
							return '';
						}
					}();
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, 'Revoked WIRE ' + (wireId + (verSuffix + '.')))),
								a: m.a + 3
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchFabric,
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchNetworks
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Revoke WIRE', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 112:
				var wireId = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							G: $elm$core$Maybe$Just(
								{br: '60', aG: '', c: wireId}),
							_: $elm$core$Maybe$Nothing
						}),
					$elm$core$Platform$Cmd$none);
			case 113:
				var v = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							G: A2(
								$elm$core$Maybe$map,
								function (f) {
									return _Utils_update(
										f,
										{aG: v});
								},
								model.G)
						}),
					$elm$core$Platform$Cmd$none);
			case 114:
				var v = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							G: A2(
								$elm$core$Maybe$map,
								function (f) {
									return _Utils_update(
										f,
										{br: v});
								},
								model.G)
						}),
					$elm$core$Platform$Cmd$none);
			case 115:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{G: $elm$core$Maybe$Nothing}),
					$elm$core$Platform$Cmd$none);
			case 116:
				var _v38 = model.G;
				if (_v38.$ === 1) {
					return _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
				} else {
					var af = _v38.a;
					var portText = $elm$core$String$trim(af.aG);
					return $elm$core$String$isEmpty(portText) ? _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 1, 'Port name is required to arm a port.'))
							}),
						$elm$core$Platform$Cmd$none) : _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 2, 'Arming ' + (portText + (' on ' + (af.c + '…'))))),
								a: model.a + 1
							}),
						$author$project$Main$submitArmPort(af));
				}
			case 117:
				var wireId = msg.a;
				var portName = msg.b;
				var result = msg.c;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								G: $elm$core$Maybe$Nothing,
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, 'Armed port ' + (portName + (' on ' + (wireId + '.')))))
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Arm port', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 118:
				var enabled = msg.a;
				var verb = enabled ? 'Enabling' : 'Disabling';
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, verb + ' wireless meshing…')),
							a: model.a + 1
						}),
					$author$project$Main$submitMeshing(enabled));
			case 119:
				var enabled = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var gen = result.a;
					var stateText = enabled ? 'enabled' : 'disabled';
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Wireless meshing ' + (stateText + (' (gen ' + ($elm$core$String$fromInt(gen) + ').'))))),
								a: m.a + 3
							}),
						$elm$core$Platform$Cmd$batch(
							_List_fromArray(
								[
									$author$project$Main$fetchBackhaul,
									$author$project$Main$fetchStatus(0),
									$author$project$Main$fetchIntentHistory
								])));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Meshing update', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 120:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							a: model.a + 1,
							ad: function () {
								var _v41 = model.ad;
								if (_v41.$ === 2) {
									var r = _v41.a;
									return $author$project$Main$Loaded(r);
								} else {
									return $author$project$Main$Loading;
								}
							}()
						}),
					$author$project$Main$fetchRf);
			case 121:
				var force = msg.a;
				var labelText = force ? 'Force re-planning RF channels…' : 'Re-planning RF channels…';
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, labelText)),
							a: model.a + 1
						}),
					$author$project$Main$submitRfReplan(force));
			case 122:
				var force = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var plan = result.a;
					var prefix = force ? 'Force re-planned RF' : 'Re-planned RF';
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										prefix + (' (plan v' + ($elm$core$String$fromInt(plan.cn) + ').')))),
								a: m.a + 1
							}),
						$author$project$Main$fetchRf);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'RF re-plan', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 123:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							a: model.a + 1,
							E: function () {
								var _v43 = model.E;
								if (_v43.$ === 2) {
									var u = _v43.a;
									return $author$project$Main$Loaded(u);
								} else {
									return $author$project$Main$Loading;
								}
							}()
						}),
					$author$project$Main$fetchUpgrades($author$project$Main$GotUpgrades));
			case 124:
				return $author$project$Main$hasActiveUpgrade(model.E) ? _Utils_Tuple2(
					model,
					$author$project$Main$fetchUpgrades($author$project$Main$GotUpgradesPoll)) : _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
			case 125:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateUpgradeForm,
						function (f) {
							return _Utils_update(
								f,
								{au: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 126:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateUpgradeForm,
						function (f) {
							return _Utils_update(
								f,
								{bl: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 127:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateUpgradeForm,
						function (f) {
							return _Utils_update(
								f,
								{bw: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 128:
				var rel = $elm$core$String$trim(model.aK.au);
				return $elm$core$String$isEmpty(rel) ? _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 1, 'Target release is required.'))
						}),
					$elm$core$Platform$Cmd$none) : _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Starting rolling upgrade to ' + (rel + '…'))),
							a: model.a + 1
						}),
					$author$project$Main$submitStartUpgrade(model.aK));
			case 129:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var run = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, 'Started upgrade ' + (run.by + (' for ' + (run.au + '.'))))),
								a: m.a + 1,
								aK: $author$project$Main$initialUpgradeForm
							}),
						$author$project$Main$fetchUpgrades($author$project$Main$GotUpgrades));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Start upgrade', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 130:
				var runId = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Aborting upgrade ' + (runId + '…'))),
							a: model.a + 1
						}),
					$author$project$Main$submitAbortUpgrade(runId));
			case 131:
				var runId = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var aborted = result.a;
					var msgText = aborted ? ('Aborted upgrade ' + (runId + '.')) : ('Upgrade ' + (runId + ' was already finished.'));
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, msgText)),
								a: m.a + 1
							}),
						$author$project$Main$fetchUpgrades($author$project$Main$GotUpgrades));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Abort upgrade', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 132:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							u: function () {
								var _v46 = model.u;
								if (_v46.$ === 2) {
									var a = _v46.a;
									return $author$project$Main$Loaded(a);
								} else {
									return $author$project$Main$Loading;
								}
							}(),
							a: model.a + 2,
							O: function () {
								var _v47 = model.O;
								if (_v47.$ === 2) {
									var t = _v47.a;
									return $author$project$Main$Loaded(t);
								} else {
									return $author$project$Main$Loading;
								}
							}()
						}),
					$elm$core$Platform$Cmd$batch(
						_List_fromArray(
							[
								$author$project$Main$fetchAlerts(model.N),
								$author$project$Main$fetchTelemetry(false)
							])));
			case 133:
				var nextShow = !model.N;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{a: model.a + 1, N: nextShow}),
					$author$project$Main$fetchAlerts(nextShow));
			case 134:
				var alertId = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{a: model.a + 1}),
					A2(
						$author$project$Main$submitAckAlert,
						$elm$core$Maybe$Just(alertId),
						false));
			case 135:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Acknowledging all alerts…')),
							a: model.a + 1
						}),
					A2($author$project$Main$submitAckAlert, $elm$core$Maybe$Nothing, true));
			case 136:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var count = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Acknowledged ' + ($elm$core$String$fromInt(count) + (' alert' + ($author$project$Main$plural(count) + '.'))))),
								a: m.a + 1
							}),
						$author$project$Main$fetchAlerts(m.N));
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Acknowledge alert', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 137:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Collecting live telemetry from WIREs…')),
							a: model.a + 2
						}),
					$elm$core$Platform$Cmd$batch(
						_List_fromArray(
							[
								$author$project$Main$fetchTelemetry(true),
								$author$project$Main$fetchAlerts(model.N)
							])));
			case 138:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							x: function () {
								var _v49 = model.x;
								if (_v49.$ === 2) {
									var c = _v49.a;
									return $author$project$Main$Loaded(c);
								} else {
									return $author$project$Main$Loading;
								}
							}(),
							a: model.a + 1
						}),
					$author$project$Main$fetchCluster);
			case 139:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							b: $elm$core$Maybe$Just(
								A2($author$project$Main$Feedback, 2, 'Requesting leader step-down…')),
							a: model.a + 1
						}),
					$author$project$Main$submitStepDown);
			case 140:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, 'Leader step-down initiated.')),
								a: m.a + 1
							}),
						$author$project$Main$fetchCluster);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Step down', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 141:
				var nodeId = msg.a;
				var maybeHeadId = msg.b;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							H: $elm$core$Maybe$Just(
								{
									aP: A2($elm$core$Maybe$withDefault, '', maybeHeadId),
									L: nodeId
								})
						}),
					$elm$core$Platform$Cmd$none);
			case 142:
				var v = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{
							H: A2(
								$elm$core$Maybe$map,
								function (c) {
									return _Utils_update(
										c,
										{aP: v});
								},
								model.H)
						}),
					$elm$core$Platform$Cmd$none);
			case 143:
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{H: $elm$core$Maybe$Nothing}),
					$elm$core$Platform$Cmd$none);
			case 144:
				var _v51 = model.H;
				if (_v51.$ === 1) {
					return _Utils_Tuple2(model, $elm$core$Platform$Cmd$none);
				} else {
					var conf = _v51.a;
					var hid = $elm$core$String$trim(conf.aP);
					return $elm$core$String$isEmpty(hid) ? _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 1, 'HEAD ID (hex) is required to remove a cluster member.'))
							}),
						$elm$core$Platform$Cmd$none) : _Utils_Tuple2(
						_Utils_update(
							model,
							{
								H: $elm$core$Maybe$Nothing,
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										2,
										'Removing cluster member ' + ($elm$core$String$fromInt(conf.L) + '…'))),
								a: model.a + 1
							}),
						A2($author$project$Main$submitRemoveMember, conf.L, hid));
				}
			case 145:
				var nodeId = msg.a;
				var result = msg.b;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var st = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								x: $author$project$Main$Loaded(st),
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										0,
										'Removed cluster member ' + ($elm$core$String$fromInt(nodeId) + '.')))
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Remove member', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 146:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateAddMember,
						function (f) {
							return _Utils_update(
								f,
								{L: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 147:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateAddMember,
						function (f) {
							return _Utils_update(
								f,
								{aV: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 148:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateAddMember,
						function (f) {
							return _Utils_update(
								f,
								{aS: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 149:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateAddMember,
						function (f) {
							return _Utils_update(
								f,
								{aW: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 150:
				var v = msg.a;
				return _Utils_Tuple2(
					A2(
						$author$project$Main$updateAddMember,
						function (f) {
							return _Utils_update(
								f,
								{aQ: v});
						},
						model),
					$elm$core$Platform$Cmd$none);
			case 151:
				var _v53 = $elm$core$String$toInt(
					$elm$core$String$trim(model.ax.L));
				if (_v53.$ === 1) {
					return _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 1, 'Node ID must be a positive integer.'))
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var nid = _v53.a;
					return (nid <= 0) ? _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 1, 'Node ID must be a positive integer.'))
							}),
						$elm$core$Platform$Cmd$none) : _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										2,
										'Adding cluster member ' + ($elm$core$String$fromInt(nid) + '…'))),
								a: model.a + 1
							}),
						A2($author$project$Main$submitAddMember, nid, model.ax));
				}
			case 152:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var st = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								ax: $author$project$Main$initialAddMemberForm,
								x: $author$project$Main$Loaded(st),
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, 'Added cluster member.'))
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Add member', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
			case 153:
				var v = msg.a;
				return _Utils_Tuple2(
					_Utils_update(
						model,
						{ba: v}),
					$elm$core$Platform$Cmd$none);
			case 154:
				var parsed = $author$project$Main$parseIntList(model.ba);
				if (parsed.$ === 1) {
					var errMsg = parsed.a;
					return _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 1, errMsg))
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var ids = parsed.a;
					return $elm$core$List$isEmpty(ids) ? _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 1, 'Enter at least one voter node ID.'))
							}),
						$elm$core$Platform$Cmd$none) : _Utils_Tuple2(
						_Utils_update(
							model,
							{
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 2, 'Promoting cluster voters…')),
								a: model.a + 1
							}),
						$author$project$Main$submitPromoteVoters(ids));
				}
			default:
				var result = msg.a;
				var m = $author$project$Main$decInFlight(model);
				if (!result.$) {
					var st = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								x: $author$project$Main$Loaded(st),
								b: $elm$core$Maybe$Just(
									A2($author$project$Main$Feedback, 0, 'Updated cluster voters.')),
								ba: ''
							}),
						$elm$core$Platform$Cmd$none);
				} else {
					var err = result.a;
					return _Utils_Tuple2(
						_Utils_update(
							m,
							{
								b: $elm$core$Maybe$Just(
									A2(
										$author$project$Main$Feedback,
										1,
										A2($author$project$Main$formatApiError, 'Promote voters', err)))
							}),
						$elm$core$Platform$Cmd$none);
				}
		}
	});
var $elm$html$Html$Attributes$stringProperty = F2(
	function (key, string) {
		return A2(
			_VirtualDom_property,
			key,
			$elm$json$Json$Encode$string(string));
	});
var $elm$html$Html$Attributes$class = $elm$html$Html$Attributes$stringProperty('className');
var $elm$html$Html$div = _VirtualDom_node('div');
var $elm$virtual_dom$VirtualDom$text = _VirtualDom_text;
var $elm$html$Html$text = $elm$virtual_dom$VirtualDom$text;
var $author$project$Main$RetryStatus = {$: 5};
var $elm$html$Html$button = _VirtualDom_node('button');
var $elm$html$Html$h2 = _VirtualDom_node('h2');
var $elm$html$Html$main_ = _VirtualDom_node('main');
var $elm$virtual_dom$VirtualDom$Normal = function (a) {
	return {$: 0, a: a};
};
var $elm$virtual_dom$VirtualDom$on = _VirtualDom_on;
var $elm$html$Html$Events$on = F2(
	function (event, decoder) {
		return A2(
			$elm$virtual_dom$VirtualDom$on,
			event,
			$elm$virtual_dom$VirtualDom$Normal(decoder));
	});
var $elm$html$Html$Events$onClick = function (msg) {
	return A2(
		$elm$html$Html$Events$on,
		'click',
		$elm$json$Json$Decode$succeed(msg));
};
var $elm$html$Html$section = _VirtualDom_node('section');
var $elm$html$Html$Attributes$type_ = $elm$html$Html$Attributes$stringProperty('type');
var $author$project$Main$RefreshCluster = {$: 138};
var $elm$virtual_dom$VirtualDom$attribute = F2(
	function (key, value) {
		return A2(
			_VirtualDom_attribute,
			_VirtualDom_noOnOrFormAction(key),
			_VirtualDom_noJavaScriptOrHtmlUri(value));
	});
var $elm$html$Html$Attributes$attribute = $elm$virtual_dom$VirtualDom$attribute;
var $elm$html$Html$span = _VirtualDom_node('span');
var $author$project$Main$detailStatic = F3(
	function (keyText, valText, valClass) {
		return A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('detail-row')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('detail-key')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(keyText)
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('detail-val ' + valClass)
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(valText)
						]))
				]));
	});
var $elm$html$Html$Attributes$boolProperty = F2(
	function (key, bool) {
		return A2(
			_VirtualDom_property,
			key,
			$elm$json$Json$Encode$bool(bool));
	});
var $elm$html$Html$Attributes$disabled = $elm$html$Html$Attributes$boolProperty('disabled');
var $author$project$Main$formatIntList = function (xs) {
	return $elm$core$List$isEmpty(xs) ? 'none' : A2(
		$elm$core$String$join,
		', ',
		A2($elm$core$List$map, $elm$core$String$fromInt, xs));
};
var $elm$html$Html$h3 = _VirtualDom_node('h3');
var $author$project$Main$normalizeClusterRole = function (c) {
	return ((!c.bp) || (c.bO === 'single')) ? 'standalone' : c.bO;
};
var $author$project$Main$AskRemoveMember = F2(
	function (a, b) {
		return {$: 141, a: a, b: b};
	});
var $author$project$Main$CancelRemoveMember = {$: 143};
var $author$project$Main$ConfirmRemoveMember = {$: 144};
var $author$project$Main$StepDownLeader = {$: 139};
var $author$project$Main$UpdateRemoveHeadId = function (a) {
	return {$: 142, a: a};
};
var $elm$core$Set$Set_elm_builtin = $elm$core$Basics$identity;
var $elm$core$Set$empty = $elm$core$Dict$empty;
var $elm$core$Set$insert = F2(
	function (key, _v0) {
		var dict = _v0;
		return A3($elm$core$Dict$insert, key, 0, dict);
	});
var $elm$core$Set$fromList = function (list) {
	return A3($elm$core$List$foldl, $elm$core$Set$insert, $elm$core$Set$empty, list);
};
var $elm$html$Html$input = _VirtualDom_node('input');
var $elm$core$Dict$member = F2(
	function (key, dict) {
		var _v0 = A2($elm$core$Dict$get, key, dict);
		if (!_v0.$) {
			return true;
		} else {
			return false;
		}
	});
var $elm$core$Set$member = F2(
	function (key, _v0) {
		var dict = _v0;
		return A2($elm$core$Dict$member, key, dict);
	});
var $author$project$Main$nonEmptyOrDash = function (s) {
	var t = $elm$core$String$trim(s);
	return $elm$core$String$isEmpty(t) ? '—' : t;
};
var $elm$html$Html$Events$alwaysStop = function (x) {
	return _Utils_Tuple2(x, true);
};
var $elm$virtual_dom$VirtualDom$MayStopPropagation = function (a) {
	return {$: 1, a: a};
};
var $elm$html$Html$Events$stopPropagationOn = F2(
	function (event, decoder) {
		return A2(
			$elm$virtual_dom$VirtualDom$on,
			event,
			$elm$virtual_dom$VirtualDom$MayStopPropagation(decoder));
	});
var $elm$json$Json$Decode$at = F2(
	function (fields, decoder) {
		return A3($elm$core$List$foldr, $elm$json$Json$Decode$field, decoder, fields);
	});
var $elm$html$Html$Events$targetValue = A2(
	$elm$json$Json$Decode$at,
	_List_fromArray(
		['target', 'value']),
	$elm$json$Json$Decode$string);
var $elm$html$Html$Events$onInput = function (tagger) {
	return A2(
		$elm$html$Html$Events$stopPropagationOn,
		'input',
		A2(
			$elm$json$Json$Decode$map,
			$elm$html$Html$Events$alwaysStop,
			A2($elm$json$Json$Decode$map, tagger, $elm$html$Html$Events$targetValue)));
};
var $elm$html$Html$Attributes$placeholder = $elm$html$Html$Attributes$stringProperty('placeholder');
var $elm$html$Html$table = _VirtualDom_node('table');
var $elm$html$Html$tbody = _VirtualDom_node('tbody');
var $elm$html$Html$td = _VirtualDom_node('td');
var $elm$html$Html$th = _VirtualDom_node('th');
var $elm$html$Html$thead = _VirtualDom_node('thead');
var $elm$html$Html$Attributes$title = $elm$html$Html$Attributes$stringProperty('title');
var $elm$html$Html$tr = _VirtualDom_node('tr');
var $author$project$Main$truncateStr = F2(
	function (maxLen, s) {
		var t = $elm$core$String$trim(s);
		return $elm$core$String$isEmpty(t) ? '—' : ((_Utils_cmp(
			$elm$core$String$length(t),
			maxLen) < 1) ? t : (A2($elm$core$String$left, maxLen, t) + '…'));
	});
var $elm$html$Html$Attributes$value = $elm$html$Html$Attributes$stringProperty('value');
var $author$project$Main$viewClusterMembers = F2(
	function (c, model) {
		var voterSet = $elm$core$Set$fromList(c.bh);
		var nodeIdsFromMeta = A2(
			$elm$core$List$filterMap,
			$elm$core$String$toInt,
			$elm$core$Dict$keys(c.b3));
		var learnerSet = $elm$core$Set$fromList(c.bM);
		var isBusy = model.a > 0;
		var allIds = $elm$core$Set$toList(
			$elm$core$Set$fromList(
				_Utils_ap(
					nodeIdsFromMeta,
					_Utils_ap(c.bh, c.bM))));
		return A2(
			$elm$html$Html$div,
			_List_Nil,
			_List_fromArray(
				[
					A2(
					$elm$html$Html$h3,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('subsection-title')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$span,
							_List_Nil,
							_List_fromArray(
								[
									$elm$html$Html$text('Members')
								]))
						])),
					$elm$core$List$isEmpty(allIds) ? A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('empty-line')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('No Raft cluster members configured (standalone mode).')
						])) : A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('table-wrap')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$table,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('data-table')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$thead,
									_List_Nil,
									_List_fromArray(
										[
											A2(
											$elm$html$Html$tr,
											_List_Nil,
											_List_fromArray(
												[
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Node')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Role')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Mgmt Endpoint')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Raft Addr')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('HTTP Addr')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Pubkey')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('')
														]))
												]))
										])),
									A2(
									$elm$html$Html$tbody,
									_List_Nil,
									A2(
										$elm$core$List$map,
										function (nid) {
											var meta = A2(
												$elm$core$Dict$get,
												$elm$core$String$fromInt(nid),
												c.b3);
											var knownHeadId = A2(
												$elm$core$Maybe$andThen,
												function ($) {
													return $.aP;
												},
												meta);
											var isLeaderNode = _Utils_eq(
												c.b1,
												$elm$core$Maybe$Just(nid));
											var roleText = isLeaderNode ? 'leader' : (A2($elm$core$Set$member, nid, voterSet) ? 'voter' : (A2($elm$core$Set$member, nid, learnerSet) ? 'learner' : 'member'));
											var roleClass = function () {
												switch (roleText) {
													case 'leader':
														return 'pill pill-ok';
													case 'voter':
														return 'pill pill-accent';
													default:
														return 'pill pill-info';
												}
											}();
											var confirmingThis = function () {
												var _v2 = model.H;
												if (!_v2.$) {
													var cr = _v2.a;
													return _Utils_eq(cr.L, nid) ? $elm$core$Maybe$Just(cr) : $elm$core$Maybe$Nothing;
												} else {
													return $elm$core$Maybe$Nothing;
												}
											}();
											return A2(
												$elm$html$Html$tr,
												_List_Nil,
												_List_fromArray(
													[
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																$elm$core$String$fromInt(nid))
															])),
														A2(
														$elm$html$Html$td,
														_List_Nil,
														_List_fromArray(
															[
																A2(
																$elm$html$Html$span,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class(roleClass)
																	]),
																_List_fromArray(
																	[
																		$elm$html$Html$text(roleText)
																	]))
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono muted')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																A2(
																	$elm$core$Maybe$withDefault,
																	'—',
																	A2(
																		$elm$core$Maybe$map,
																		$author$project$Main$nonEmptyOrDash,
																		A2(
																			$elm$core$Maybe$map,
																			function ($) {
																				return $.aS;
																			},
																			meta))))
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono muted')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																A2(
																	$elm$core$Maybe$withDefault,
																	'—',
																	A2(
																		$elm$core$Maybe$map,
																		$author$project$Main$nonEmptyOrDash,
																		A2(
																			$elm$core$Maybe$map,
																			function ($) {
																				return $.aW;
																			},
																			meta))))
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono muted')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																A2(
																	$elm$core$Maybe$withDefault,
																	'—',
																	A2(
																		$elm$core$Maybe$map,
																		$author$project$Main$nonEmptyOrDash,
																		A2(
																			$elm$core$Maybe$map,
																			function ($) {
																				return $.aQ;
																			},
																			meta))))
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono muted'),
																$elm$html$Html$Attributes$title(
																A2(
																	$elm$core$Maybe$withDefault,
																	'',
																	A2(
																		$elm$core$Maybe$map,
																		function ($) {
																			return $.cb;
																		},
																		meta)))
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																A2(
																	$elm$core$Maybe$withDefault,
																	'—',
																	A2(
																		$elm$core$Maybe$map,
																		A2(
																			$elm$core$Basics$composeR,
																			function ($) {
																				return $.cb;
																			},
																			$author$project$Main$truncateStr(14)),
																		meta)))
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('actions-cell')
															]),
														_List_fromArray(
															[
																function () {
																if (isLeaderNode) {
																	return (c.b_ && (c.bp && ($elm$core$List$length(c.bh) > 1))) ? A2(
																		$elm$html$Html$button,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$type_('button'),
																				$elm$html$Html$Attributes$class('subtle-btn'),
																				$elm$html$Html$Attributes$disabled(isBusy),
																				$elm$html$Html$Events$onClick($author$project$Main$StepDownLeader)
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Step down')
																			])) : $elm$html$Html$text('');
																} else {
																	if (!confirmingThis.$) {
																		var cr = confirmingThis.a;
																		return A2(
																			$elm$html$Html$div,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('confirm-group')
																				]),
																			_List_fromArray(
																				[
																					function () {
																					if (!knownHeadId.$) {
																						return $elm$html$Html$text('');
																					} else {
																						return A2(
																							$elm$html$Html$input,
																							_List_fromArray(
																								[
																									$elm$html$Html$Attributes$type_('text'),
																									$elm$html$Html$Attributes$class('compact-input'),
																									$elm$html$Html$Attributes$placeholder('head_id hex'),
																									$elm$html$Html$Attributes$value(cr.aP),
																									$elm$html$Html$Events$onInput($author$project$Main$UpdateRemoveHeadId)
																								]),
																							_List_Nil);
																					}
																				}(),
																					A2(
																					$elm$html$Html$span,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$class('confirm-label')
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('Confirm remove?')
																						])),
																					A2(
																					$elm$html$Html$button,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$type_('button'),
																							$elm$html$Html$Attributes$class('danger-btn'),
																							$elm$html$Html$Attributes$disabled(isBusy),
																							$elm$html$Html$Events$onClick($author$project$Main$ConfirmRemoveMember)
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('Remove')
																						])),
																					A2(
																					$elm$html$Html$button,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$type_('button'),
																							$elm$html$Html$Attributes$class('text-link'),
																							$elm$html$Html$Events$onClick($author$project$Main$CancelRemoveMember)
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('Cancel')
																						]))
																				]));
																	} else {
																		return A2(
																			$elm$html$Html$button,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$type_('button'),
																					$elm$html$Html$Attributes$class('text-link danger'),
																					$elm$html$Html$Attributes$disabled(isBusy),
																					$elm$html$Html$Events$onClick(
																					A2($author$project$Main$AskRemoveMember, nid, knownHeadId))
																				]),
																			_List_fromArray(
																				[
																					$elm$html$Html$text('Remove')
																				]));
																	}
																}
															}()
															]))
													]));
										},
										allIds))
								]))
						]))
				]));
	});
var $author$project$Main$SubmitAddMember = {$: 151};
var $author$project$Main$SubmitPromoteVoters = {$: 154};
var $author$project$Main$UpdateAddHttpAddr = function (a) {
	return {$: 150, a: a};
};
var $author$project$Main$UpdateAddMgmtEndpoint = function (a) {
	return {$: 148, a: a};
};
var $author$project$Main$UpdateAddNodeId = function (a) {
	return {$: 146, a: a};
};
var $author$project$Main$UpdateAddPubkey = function (a) {
	return {$: 147, a: a};
};
var $author$project$Main$UpdateAddRaftAddr = function (a) {
	return {$: 149, a: a};
};
var $author$project$Main$UpdatePromoteVoterIds = function (a) {
	return {$: 153, a: a};
};
var $elm$html$Html$Attributes$for = $elm$html$Html$Attributes$stringProperty('htmlFor');
var $elm$html$Html$Attributes$id = $elm$html$Html$Attributes$stringProperty('id');
var $elm$html$Html$label = _VirtualDom_node('label');
var $elm$html$Html$Attributes$maxlength = function (n) {
	return A2(
		_VirtualDom_attribute,
		'maxlength',
		$elm$core$String$fromInt(n));
};
var $elm$html$Html$Attributes$minlength = function (n) {
	return A2(
		_VirtualDom_attribute,
		'minLength',
		$elm$core$String$fromInt(n));
};
var $elm$html$Html$Attributes$required = $elm$html$Html$Attributes$boolProperty('required');
var $author$project$Main$detailInputHelper = function (cls) {
	return function (inputId) {
		return function (labelText) {
			return function (val) {
				return function (placeholderText) {
					return function (onChange) {
						return function (isReq) {
							return function (maybeMinLen) {
								return function (maybeMaxLen) {
									return function (inputType) {
										var minAttrs = function () {
											if (!maybeMinLen.$) {
												var n = maybeMinLen.a;
												return _List_fromArray(
													[
														$elm$html$Html$Attributes$minlength(n)
													]);
											} else {
												return _List_Nil;
											}
										}();
										var maxAttrs = function () {
											if (!maybeMaxLen.$) {
												var n = maybeMaxLen.a;
												return _List_fromArray(
													[
														$elm$html$Html$Attributes$maxlength(n)
													]);
											} else {
												return _List_Nil;
											}
										}();
										return A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-row')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$label,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('detail-key'),
															$elm$html$Html$Attributes$for(inputId)
														]),
													_List_fromArray(
														[
															$elm$html$Html$text(labelText)
														])),
													A2(
													$elm$html$Html$input,
													_Utils_ap(
														_List_fromArray(
															[
																$elm$html$Html$Attributes$id(inputId),
																$elm$html$Html$Attributes$class(cls),
																$elm$html$Html$Attributes$type_(inputType),
																$elm$html$Html$Attributes$value(val),
																$elm$html$Html$Attributes$placeholder(placeholderText),
																$elm$html$Html$Events$onInput(onChange),
																$elm$html$Html$Attributes$required(isReq)
															]),
														_Utils_ap(minAttrs, maxAttrs)),
													_List_Nil)
												]));
									};
								};
							};
						};
					};
				};
			};
		};
	};
};
var $author$project$Main$detailInputMono = F9(
	function (inputId, labelText, val, placeholderText, onChange, isReq, maybeMinLen, maybeMaxLen, inputType) {
		return $author$project$Main$detailInputHelper('line-input mono')(inputId)(labelText)(val)(placeholderText)(onChange)(isReq)(maybeMinLen)(maybeMaxLen)(inputType);
	});
var $elm$html$Html$details = _VirtualDom_node('details');
var $elm$html$Html$form = _VirtualDom_node('form');
var $elm$html$Html$Events$alwaysPreventDefault = function (msg) {
	return _Utils_Tuple2(msg, true);
};
var $elm$virtual_dom$VirtualDom$MayPreventDefault = function (a) {
	return {$: 2, a: a};
};
var $elm$html$Html$Events$preventDefaultOn = F2(
	function (event, decoder) {
		return A2(
			$elm$virtual_dom$VirtualDom$on,
			event,
			$elm$virtual_dom$VirtualDom$MayPreventDefault(decoder));
	});
var $elm$html$Html$Events$onSubmit = function (msg) {
	return A2(
		$elm$html$Html$Events$preventDefaultOn,
		'submit',
		A2(
			$elm$json$Json$Decode$map,
			$elm$html$Html$Events$alwaysPreventDefault,
			$elm$json$Json$Decode$succeed(msg)));
};
var $elm$html$Html$p = _VirtualDom_node('p');
var $elm$html$Html$summary = _VirtualDom_node('summary');
var $author$project$Main$viewManualClusterControls = function (model) {
	var isBusy = model.a > 0;
	var af = model.ax;
	return A2(
		$elm$html$Html$details,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('disclosure')
			]),
		_List_fromArray(
			[
				A2(
				$elm$html$Html$summary,
				_List_Nil,
				_List_fromArray(
					[
						$elm$html$Html$text('Manual Cluster Controls (external non-OpenWrt HEADs)')
					])),
				A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('disclosure-body')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$p,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-note')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('OpenWrt WIREs are enrolled automatically via auto-HA. Use these controls only when managing external non-OpenWrt HEAD peers.')
							])),
						A2(
						$elm$html$Html$h3,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('subsection-title')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$span,
								_List_Nil,
								_List_fromArray(
									[
										$elm$html$Html$text('Add Member')
									]))
							])),
						A2(
						$elm$html$Html$form,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('form-grid'),
								$elm$html$Html$Events$onSubmit($author$project$Main$SubmitAddMember),
								A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
							]),
						_List_fromArray(
							[
								A9($author$project$Main$detailInputMono, 'cl-node-id', 'Node ID', af.L, 'e.g. 2', $author$project$Main$UpdateAddNodeId, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'number'),
								A9($author$project$Main$detailInputMono, 'cl-pubkey', 'Pubkey (hex)', af.aV, 'X25519 public key hex', $author$project$Main$UpdateAddPubkey, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A9($author$project$Main$detailInputMono, 'cl-mgmt', 'Mgmt Endpoint', af.aS, 'host:port', $author$project$Main$UpdateAddMgmtEndpoint, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A9($author$project$Main$detailInputMono, 'cl-raft', 'Raft Addr', af.aW, 'host:port', $author$project$Main$UpdateAddRaftAddr, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A9($author$project$Main$detailInputMono, 'cl-http', 'HTTP Addr', af.aQ, 'http://host:port', $author$project$Main$UpdateAddHttpAddr, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('form-actions')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$span,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('row-sub')
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Adds member as a learner and updates heads.signed.')
											])),
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('submit'),
												$elm$html$Html$Attributes$class('action-btn'),
												$elm$html$Html$Attributes$disabled(isBusy)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Add member')
											]))
									]))
							])),
						A2(
						$elm$html$Html$h3,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('subsection-title')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$span,
								_List_Nil,
								_List_fromArray(
									[
										$elm$html$Html$text('Promote Voters')
									]))
							])),
						A2(
						$elm$html$Html$form,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('form-grid'),
								$elm$html$Html$Events$onSubmit($author$project$Main$SubmitPromoteVoters),
								A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
							]),
						_List_fromArray(
							[
								A9($author$project$Main$detailInputMono, 'cl-voters', 'Voter Node IDs', model.ba, 'e.g. 1, 2, 3', $author$project$Main$UpdatePromoteVoterIds, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('form-actions')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$span,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('row-sub')
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Comma-separated Raft voter node IDs (must form an odd quorum).')
											])),
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('submit'),
												$elm$html$Html$Attributes$class('action-btn'),
												$elm$html$Html$Attributes$disabled(isBusy)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Promote voters')
											]))
									]))
							]))
					]))
			]));
};
var $author$project$Main$viewClusterTab = function (model) {
	var isBusy = model.a > 0;
	return A2(
		$elm$html$Html$div,
		_List_Nil,
		_List_fromArray(
			[
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'HA Cluster')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('HA Cluster & Auto-HA')
									])),
								A2(
								$elm$html$Html$button,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$type_('button'),
										$elm$html$Html$Attributes$class('text-link'),
										$elm$html$Html$Attributes$disabled(isBusy),
										$elm$html$Html$Events$onClick($author$project$Main$RefreshCluster)
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Refresh')
									]))
							])),
						function () {
						var _v0 = model.x;
						switch (_v0.$) {
							case 0:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading cluster status…')
										]));
							case 1:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading cluster status…')
										]));
							case 3:
								var err = _v0.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							default:
								var c = _v0.a;
								return A2(
									$elm$html$Html$div,
									_List_Nil,
									_List_fromArray(
										[
											A3(
											$author$project$Main$detailStatic,
											'Mode',
											c.bp ? 'clustered' : 'single-node',
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Role',
											$author$project$Main$normalizeClusterRole(c),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Node ID',
											A2(
												$elm$core$Maybe$withDefault,
												'—',
												A2($elm$core$Maybe$map, $elm$core$String$fromInt, c.L)),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Leader',
											function () {
												var _v1 = c.b1;
												if (!_v1.$) {
													var lid = _v1.a;
													return _Utils_ap(
														$elm$core$String$fromInt(lid),
														function () {
															var _v2 = c.c3;
															if (!_v2.$) {
																var addr = _v2.a;
																return ' (' + (addr + ')');
															} else {
																return '';
															}
														}());
												} else {
													return '—';
												}
											}(),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Current Term',
											$elm$core$String$fromInt(c.cJ),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Last Applied',
											A2(
												$elm$core$Maybe$withDefault,
												'—',
												A2($elm$core$Maybe$map, $elm$core$String$fromInt, c.c1)),
											'mono'),
											A2(
											$elm$html$Html$h3,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('subsection-title')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$span,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Auto-HA')
														]))
												])),
											A3(
											$author$project$Main$detailStatic,
											'Approved WIREs',
											$elm$core$String$fromInt(c.a2.cu),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Target Voters',
											$elm$core$String$fromInt(c.a2.cl) + (' (max ' + ($elm$core$String$fromInt(c.a2.c5) + '; scales 3 / 5 / 7)')),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Voters',
											$author$project$Main$formatIntList(c.bh),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Learners',
											$author$project$Main$formatIntList(c.bM),
											'mono'),
											A3(
											$author$project$Main$detailStatic,
											'Caught-up Learners',
											$author$project$Main$formatIntList(c.a2.cC),
											'mono'),
											A2($author$project$Main$viewClusterMembers, c, model),
											$author$project$Main$viewManualClusterControls(model)
										]));
						}
					}()
					]))
			]));
};
var $author$project$Main$ApproveWire = function (a) {
	return {$: 106, a: a};
};
var $author$project$Main$RefreshFabric = {$: 105};
var $elm$core$String$replace = F3(
	function (before, after, string) {
		return A2(
			$elm$core$String$join,
			after,
			A2($elm$core$String$split, before, string));
	});
var $author$project$Main$shortTimestamp = function (raw) {
	var t = $elm$core$String$trim(raw);
	return $elm$core$String$isEmpty(t) ? '—' : A2(
		$elm$core$String$left,
		19,
		A3(
			$elm$core$String$replace,
			'Z',
			'',
			A3($elm$core$String$replace, 'T', ' ', t)));
};
var $author$project$Main$AskRevokeWire = function (a) {
	return {$: 108, a: a};
};
var $author$project$Main$CancelArmPort = {$: 115};
var $author$project$Main$CancelRevokeWire = {$: 109};
var $author$project$Main$ConfirmRevokeWire = function (a) {
	return {$: 110, a: a};
};
var $author$project$Main$OpenArmPort = function (a) {
	return {$: 112, a: a};
};
var $author$project$Main$SubmitArmPort = {$: 116};
var $author$project$Main$UpdateArmPortDuration = function (a) {
	return {$: 114, a: a};
};
var $author$project$Main$UpdateArmPortName = function (a) {
	return {$: 113, a: a};
};
var $elm$html$Html$Attributes$colspan = function (n) {
	return A2(
		_VirtualDom_attribute,
		'colspan',
		$elm$core$String$fromInt(n));
};
var $author$project$Main$viewApprovedWiresSection = F2(
	function (fab, model) {
		var verText = function () {
			var _v3 = fab.dK;
			if (!_v3.$) {
				var v = _v3.a;
				return 'wires v' + $elm$core$String$fromInt(v);
			} else {
				return 'no signed list';
			}
		}();
		var isBusy = model.a > 0;
		return A2(
			$elm$html$Html$section,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('section'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Approved WIREs')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('section-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$h2,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-title')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Approved WIREs')
								])),
							A2(
							$elm$html$Html$span,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('header-meta mono')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(verText)
								]))
						])),
					$elm$core$List$isEmpty(fab.bT) ? A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('empty-line')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('No approved WIREs.')
						])) : A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('table-wrap')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$table,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('data-table')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$thead,
									_List_Nil,
									_List_fromArray(
										[
											A2(
											$elm$html$Html$tr,
											_List_Nil,
											_List_fromArray(
												[
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('WIRE')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Role')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Uplink')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Cost')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Hops')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('')
														]))
												]))
										])),
									A2(
									$elm$html$Html$tbody,
									_List_Nil,
									A2(
										$elm$core$List$concatMap,
										function (aw) {
											var live = A2($elm$core$Dict$get, aw.c, fab.F);
											var rootBadge = function () {
												var _v2 = A2(
													$elm$core$Maybe$andThen,
													function ($) {
														return $.b$;
													},
													live);
												if (!_v2.$) {
													if (_v2.a) {
														return A2(
															$elm$html$Html$span,
															_List_fromArray(
																[
																	$elm$html$Html$Attributes$class('pill pill-ok')
																]),
															_List_fromArray(
																[
																	$elm$html$Html$text('root')
																]));
													} else {
														return A2(
															$elm$html$Html$span,
															_List_fromArray(
																[
																	$elm$html$Html$Attributes$class('pill pill-info')
																]),
															_List_fromArray(
																[
																	$elm$html$Html$text('leaf/relay')
																]));
													}
												} else {
													return A2(
														$elm$html$Html$span,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('muted')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text('—')
															]));
												}
											}();
											var uplinkText = A2(
												$elm$core$Maybe$withDefault,
												'—',
												A2(
													$elm$core$Maybe$andThen,
													function ($) {
														return $.bG;
													},
													live));
											var hopsText = A2(
												$elm$core$Maybe$withDefault,
												'—',
												A2(
													$elm$core$Maybe$map,
													$elm$core$String$fromInt,
													A2(
														$elm$core$Maybe$andThen,
														function ($) {
															return $.bu;
														},
														live)));
											var costText = A2(
												$elm$core$Maybe$withDefault,
												'—',
												A2(
													$elm$core$Maybe$map,
													$elm$core$String$fromInt,
													A2(
														$elm$core$Maybe$andThen,
														function ($) {
															return $.b8;
														},
														live)));
											var confirmingRevoke = _Utils_eq(
												model._,
												$elm$core$Maybe$Just(aw.c));
											var mainRow = A2(
												$elm$html$Html$tr,
												_List_Nil,
												_List_fromArray(
													[
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(aw.c),
																A2(
																$elm$html$Html$div,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('cell-note')
																	]),
																_List_fromArray(
																	[
																		$elm$html$Html$text(
																		'by ' + (aw.ct + (' · ' + $author$project$Main$shortTimestamp(aw.cs))))
																	]))
															])),
														A2(
														$elm$html$Html$td,
														_List_Nil,
														_List_fromArray(
															[rootBadge])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(uplinkText)
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(costText)
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(hopsText)
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('actions-cell')
															]),
														_List_fromArray(
															[
																confirmingRevoke ? A2(
																$elm$html$Html$div,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('confirm-group')
																	]),
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$span,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('confirm-label')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Confirm revoke?')
																			])),
																		A2(
																		$elm$html$Html$button,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$type_('button'),
																				$elm$html$Html$Attributes$class('danger-btn'),
																				$elm$html$Html$Attributes$disabled(isBusy),
																				$elm$html$Html$Events$onClick(
																				$author$project$Main$ConfirmRevokeWire(aw.c))
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Revoke')
																			])),
																		A2(
																		$elm$html$Html$button,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$type_('button'),
																				$elm$html$Html$Attributes$class('text-link'),
																				$elm$html$Html$Events$onClick($author$project$Main$CancelRevokeWire)
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Cancel')
																			]))
																	])) : A2(
																$elm$html$Html$div,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('inline-actions')
																	]),
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$button,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$type_('button'),
																				$elm$html$Html$Attributes$class('text-link'),
																				$elm$html$Html$Attributes$disabled(isBusy),
																				$elm$html$Html$Events$onClick(
																				$author$project$Main$OpenArmPort(aw.c))
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Arm port')
																			])),
																		A2(
																		$elm$html$Html$button,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$type_('button'),
																				$elm$html$Html$Attributes$class('text-link danger'),
																				$elm$html$Html$Attributes$disabled(isBusy),
																				$elm$html$Html$Events$onClick(
																				$author$project$Main$AskRevokeWire(aw.c))
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Revoke')
																			]))
																	]))
															]))
													]));
											var armingThis = function () {
												var _v1 = model.G;
												if (!_v1.$) {
													var af = _v1.a;
													return _Utils_eq(af.c, aw.c) ? $elm$core$Maybe$Just(af) : $elm$core$Maybe$Nothing;
												} else {
													return $elm$core$Maybe$Nothing;
												}
											}();
											if (armingThis.$ === 1) {
												return _List_fromArray(
													[mainRow]);
											} else {
												var af = armingThis.a;
												return _List_fromArray(
													[
														mainRow,
														A2(
														$elm$html$Html$tr,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('sub-row')
															]),
														_List_fromArray(
															[
																A2(
																$elm$html$Html$td,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$colspan(6)
																	]),
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$form,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('inline-form-bar'),
																				$elm$html$Html$Events$onSubmit($author$project$Main$SubmitArmPort)
																			]),
																		_List_fromArray(
																			[
																				A2(
																				$elm$html$Html$span,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$class('detail-key')
																					]),
																				_List_fromArray(
																					[
																						$elm$html$Html$text('Arm port')
																					])),
																				A2(
																				$elm$html$Html$input,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$type_('text'),
																						$elm$html$Html$Attributes$class('compact-input'),
																						$elm$html$Html$Attributes$placeholder('e.g. lan2'),
																						$elm$html$Html$Attributes$value(af.aG),
																						$elm$html$Html$Events$onInput($author$project$Main$UpdateArmPortName),
																						$elm$html$Html$Attributes$required(true)
																					]),
																				_List_Nil),
																				A2(
																				$elm$html$Html$input,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$type_('number'),
																						$elm$html$Html$Attributes$class('compact-input narrow'),
																						$elm$html$Html$Attributes$placeholder('60'),
																						$elm$html$Html$Attributes$value(af.br),
																						$elm$html$Html$Events$onInput($author$project$Main$UpdateArmPortDuration)
																					]),
																				_List_Nil),
																				A2(
																				$elm$html$Html$span,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$class('row-sub')
																					]),
																				_List_fromArray(
																					[
																						$elm$html$Html$text('sec')
																					])),
																				A2(
																				$elm$html$Html$button,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$type_('submit'),
																						$elm$html$Html$Attributes$class('subtle-btn'),
																						$elm$html$Html$Attributes$disabled(isBusy)
																					]),
																				_List_fromArray(
																					[
																						$elm$html$Html$text('Arm')
																					])),
																				A2(
																				$elm$html$Html$button,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$type_('button'),
																						$elm$html$Html$Attributes$class('text-link'),
																						$elm$html$Html$Events$onClick($author$project$Main$CancelArmPort)
																					]),
																				_List_fromArray(
																					[
																						$elm$html$Html$text('Cancel')
																					]))
																			]))
																	]))
															]))
													]);
											}
										},
										fab.bT))
								]))
						]))
				]));
	});
var $author$project$Main$ToggleMeshing = function (a) {
	return {$: 118, a: a};
};
var $elm$core$List$takeReverse = F3(
	function (n, list, kept) {
		takeReverse:
		while (true) {
			if (n <= 0) {
				return kept;
			} else {
				if (!list.b) {
					return kept;
				} else {
					var x = list.a;
					var xs = list.b;
					var $temp$n = n - 1,
						$temp$list = xs,
						$temp$kept = A2($elm$core$List$cons, x, kept);
					n = $temp$n;
					list = $temp$list;
					kept = $temp$kept;
					continue takeReverse;
				}
			}
		}
	});
var $elm$core$List$takeTailRec = F2(
	function (n, list) {
		return $elm$core$List$reverse(
			A3($elm$core$List$takeReverse, n, list, _List_Nil));
	});
var $elm$core$List$takeFast = F3(
	function (ctr, n, list) {
		if (n <= 0) {
			return _List_Nil;
		} else {
			var _v0 = _Utils_Tuple2(n, list);
			_v0$1:
			while (true) {
				_v0$5:
				while (true) {
					if (!_v0.b.b) {
						return list;
					} else {
						if (_v0.b.b.b) {
							switch (_v0.a) {
								case 1:
									break _v0$1;
								case 2:
									var _v2 = _v0.b;
									var x = _v2.a;
									var _v3 = _v2.b;
									var y = _v3.a;
									return _List_fromArray(
										[x, y]);
								case 3:
									if (_v0.b.b.b.b) {
										var _v4 = _v0.b;
										var x = _v4.a;
										var _v5 = _v4.b;
										var y = _v5.a;
										var _v6 = _v5.b;
										var z = _v6.a;
										return _List_fromArray(
											[x, y, z]);
									} else {
										break _v0$5;
									}
								default:
									if (_v0.b.b.b.b && _v0.b.b.b.b.b) {
										var _v7 = _v0.b;
										var x = _v7.a;
										var _v8 = _v7.b;
										var y = _v8.a;
										var _v9 = _v8.b;
										var z = _v9.a;
										var _v10 = _v9.b;
										var w = _v10.a;
										var tl = _v10.b;
										return (ctr > 1000) ? A2(
											$elm$core$List$cons,
											x,
											A2(
												$elm$core$List$cons,
												y,
												A2(
													$elm$core$List$cons,
													z,
													A2(
														$elm$core$List$cons,
														w,
														A2($elm$core$List$takeTailRec, n - 4, tl))))) : A2(
											$elm$core$List$cons,
											x,
											A2(
												$elm$core$List$cons,
												y,
												A2(
													$elm$core$List$cons,
													z,
													A2(
														$elm$core$List$cons,
														w,
														A3($elm$core$List$takeFast, ctr + 1, n - 4, tl)))));
									} else {
										break _v0$5;
									}
							}
						} else {
							if (_v0.a === 1) {
								break _v0$1;
							} else {
								break _v0$5;
							}
						}
					}
				}
				return list;
			}
			var _v1 = _v0.b;
			var x = _v1.a;
			return _List_fromArray(
				[x]);
		}
	});
var $elm$core$List$take = F2(
	function (n, list) {
		return A3($elm$core$List$takeFast, 0, n, list);
	});
var $elm$core$Tuple$second = function (_v0) {
	var y = _v0.b;
	return y;
};
var $elm$html$Html$Attributes$classList = function (classes) {
	return $elm$html$Html$Attributes$class(
		A2(
			$elm$core$String$join,
			' ',
			A2(
				$elm$core$List$map,
				$elm$core$Tuple$first,
				A2($elm$core$List$filter, $elm$core$Tuple$second, classes))));
};
var $author$project$Main$viewToggle = F4(
	function (isActive, labelText, onPress, isDisabled) {
		return A2(
			$elm$html$Html$button,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$type_('button'),
					$elm$html$Html$Attributes$classList(
					_List_fromArray(
						[
							_Utils_Tuple2('toggle', true),
							_Utils_Tuple2('active', isActive)
						])),
					A2(
					$elm$html$Html$Attributes$attribute,
					'aria-pressed',
					isActive ? 'true' : 'false'),
					$elm$html$Html$Attributes$disabled(isDisabled),
					$elm$html$Html$Events$onClick(onPress)
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('toggle-mark')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(
							isActive ? '[x]' : '[ ]')
						])),
					A2(
					$elm$html$Html$span,
					_List_Nil,
					_List_fromArray(
						[
							$elm$html$Html$text(labelText)
						]))
				]));
	});
var $author$project$Main$viewBackhaulSection = function (model) {
	var isBusy = model.a > 0;
	return A2(
		$elm$html$Html$section,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('section'),
				A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Wireless backhaul and meshing')
			]),
		_List_fromArray(
			[
				A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section-head')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$h2,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-title')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('Wireless Backhaul & Meshing')
							]))
					])),
				function () {
				var _v0 = model.ak;
				switch (_v0.$) {
					case 0:
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Loading backhaul status…')
								]));
					case 1:
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Loading backhaul status…')
								]));
					case 3:
						var err = _v0.a;
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(err)
								]));
					default:
						var bh = _v0.a;
						var wireEntries = $elm$core$Dict$toList(bh.F);
						return A2(
							$elm$html$Html$div,
							_List_Nil,
							_List_fromArray(
								[
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-row')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Meshing')
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('option-group')
												]),
											_List_fromArray(
												[
													A4(
													$author$project$Main$viewToggle,
													bh.bN,
													bh.bN ? 'Enabled site-wide' : 'Disabled site-wide',
													$author$project$Main$ToggleMeshing(!bh.bN),
													isBusy)
												]))
										])),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-row')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('DPP C-sign')
												])),
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-val mono muted'),
													$elm$html$Html$Attributes$title(bh.bW)
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(
													A2($author$project$Main$truncateStr, 32, bh.bW))
												]))
										])),
									A2(
									$elm$html$Html$h3,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('subsection-title')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_Nil,
											_List_fromArray(
												[
													$elm$html$Html$text('Per-WIRE Backhaul')
												]))
										])),
									$elm$core$List$isEmpty(wireEntries) ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('No connected WIREs reporting backhaul status.')
										])) : A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('table-wrap')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$table,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('data-table')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$thead,
													_List_Nil,
													_List_fromArray(
														[
															A2(
															$elm$html$Html$tr,
															_List_Nil,
															_List_fromArray(
																[
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('WIRE')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Parent')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('PHY Rate')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Channel')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Peers')
																		]))
																]))
														])),
													A2(
													$elm$html$Html$tbody,
													_List_Nil,
													A2(
														$elm$core$List$map,
														function (_v1) {
															var wid = _v1.a;
															var info = _v1.b;
															return A2(
																$elm$html$Html$tr,
																_List_Nil,
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(wid)
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				A2($elm$core$Maybe$withDefault, '—', info.dc))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				A2(
																					$elm$core$Maybe$withDefault,
																					'—',
																					A2(
																						$elm$core$Maybe$map,
																						function (r) {
																							return $elm$core$String$fromInt(r) + ' Mbps';
																						},
																						info.df)))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				function () {
																					var _v2 = _Utils_Tuple2(info.a3, info.bL);
																					if (!_v2.a.$) {
																						var ch = _v2.a.a;
																						return 'ch ' + $elm$core$String$fromInt(ch);
																					} else {
																						if (!_v2.b.$) {
																							var _v3 = _v2.a;
																							var f = _v2.b.a;
																							return $elm$core$String$fromInt(f) + ' MHz';
																						} else {
																							return '—';
																						}
																					}
																				}())
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				A2(
																					$elm$core$Maybe$withDefault,
																					'—',
																					A2($elm$core$Maybe$map, $elm$core$String$fromInt, info.de)))
																			]))
																	]));
														},
														wireEntries))
												]))
										])),
									A2(
									$elm$html$Html$h3,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('subsection-title')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_Nil,
											_List_fromArray(
												[
													$elm$html$Html$text('Recent DPP Relay Events')
												]))
										])),
									$elm$core$List$isEmpty(bh.bX) ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('No recent DPP relay frames.')
										])) : A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('table-wrap')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$table,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('data-table')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$thead,
													_List_Nil,
													_List_fromArray(
														[
															A2(
															$elm$html$Html$tr,
															_List_Nil,
															_List_fromArray(
																[
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Time')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('WIRE')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Enrollee MAC')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Freq')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Type')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Method')
																		]))
																]))
														])),
													A2(
													$elm$html$Html$tbody,
													_List_Nil,
													A2(
														$elm$core$List$map,
														function (ev) {
															return A2(
																$elm$html$Html$tr,
																_List_Nil,
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono muted')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$author$project$Main$shortTimestamp(ev.a1))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(ev.c)
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(ev.bt.cN)
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$elm$core$String$fromInt(ev.bt.bL) + ' MHz')
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$elm$core$String$fromInt(ev.bt.cS))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono muted')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$author$project$Main$nonEmptyOrDash(ev.bt.cA))
																			]))
																	]));
														},
														A2($elm$core$List$take, 25, bh.bX)))
												]))
										]))
								]));
				}
			}()
			]));
};
var $author$project$Main$viewFabricAlertsSection = function (alerts) {
	return A2(
		$elm$html$Html$section,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('section'),
				A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Recent fabric events')
			]),
		_List_fromArray(
			[
				A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section-head')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$h2,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-title')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('Recent Fabric Alerts')
							]))
					])),
				A2(
				$elm$html$Html$div,
				_List_Nil,
				A2(
					$elm$core$List$map,
					function (a) {
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('row')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('row-main')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('row-title')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(a.a8)
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('row-sub mono')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(a.c)
												]))
										])),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('row-meta mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											$author$project$Main$shortTimestamp(a.a1))
										]))
								]));
					},
					A2($elm$core$List$take, 20, alerts)))
			]));
};
var $author$project$Main$viewFabricTab = function (model) {
	var isBusy = model.a > 0;
	return A2(
		$elm$html$Html$div,
		_List_Nil,
		_List_fromArray(
			[
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Fabric')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Pending Adoptions')
									])),
								A2(
								$elm$html$Html$button,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$type_('button'),
										$elm$html$Html$Attributes$class('text-link'),
										$elm$html$Html$Events$onClick($author$project$Main$RefreshFabric),
										$elm$html$Html$Attributes$disabled(isBusy)
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Refresh')
									]))
							])),
						function () {
						var _v0 = model.m;
						switch (_v0.$) {
							case 0:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading fabric status…')
										]));
							case 1:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading fabric status…')
										]));
							case 3:
								var err = _v0.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							default:
								var fab = _v0.a;
								return $elm$core$List$isEmpty(fab.a9) ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('No WIREs awaiting adoption.')
										])) : A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('table-wrap')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$table,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('data-table')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$thead,
													_List_Nil,
													_List_fromArray(
														[
															A2(
															$elm$html$Html$tr,
															_List_Nil,
															_List_fromArray(
																[
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('WIRE')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Fingerprint')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Port')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Reported By')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('')
																		]))
																]))
														])),
													A2(
													$elm$html$Html$tbody,
													_List_Nil,
													A2(
														$elm$core$List$map,
														function (p) {
															return A2(
																$elm$html$Html$tr,
																_List_Nil,
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(p.c),
																				A2(
																				$elm$html$Html$div,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$class('cell-note')
																					]),
																				_List_fromArray(
																					[
																						$elm$html$Html$text(
																						$author$project$Main$shortTimestamp(p.b0))
																					]))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono muted'),
																				$elm$html$Html$Attributes$title(p.bs)
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				A2($author$project$Main$truncateStr, 18, p.bs))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$author$project$Main$nonEmptyOrDash(p.b5))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono muted')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$author$project$Main$nonEmptyOrDash(p.cc))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('actions-cell')
																			]),
																		_List_fromArray(
																			[
																				A2(
																				$elm$html$Html$button,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$type_('button'),
																						$elm$html$Html$Attributes$class('action-btn'),
																						$elm$html$Html$Attributes$disabled(isBusy),
																						$elm$html$Html$Events$onClick(
																						$author$project$Main$ApproveWire(p.c))
																					]),
																				_List_fromArray(
																					[
																						$elm$html$Html$text('Approve')
																					]))
																			]))
																	]));
														},
														fab.a9))
												]))
										]));
						}
					}()
					])),
				function () {
				var _v1 = model.m;
				if (_v1.$ === 2) {
					var fab = _v1.a;
					return A2(
						$elm$html$Html$div,
						_List_Nil,
						_List_fromArray(
							[
								A2($author$project$Main$viewApprovedWiresSection, fab, model),
								$elm$core$List$isEmpty(fab.u) ? $elm$html$Html$text('') : $author$project$Main$viewFabricAlertsSection(fab.u)
							]));
				} else {
					return $elm$html$Html$text('');
				}
			}(),
				$author$project$Main$viewBackhaulSection(model)
			]));
};
var $author$project$Main$AckAlert = function (a) {
	return {$: 134, a: a};
};
var $author$project$Main$AckAllAlerts = {$: 135};
var $author$project$Main$CollectTelemetry = {$: 137};
var $author$project$Main$RefreshHealth = {$: 132};
var $author$project$Main$ToggleShowAckedAlerts = {$: 133};
var $elm$html$Html$a = _VirtualDom_node('a');
var $elm$html$Html$Attributes$href = function (url) {
	return A2(
		$elm$html$Html$Attributes$stringProperty,
		'href',
		_VirtualDom_noJavaScriptUri(url));
};
var $elm$html$Html$Attributes$rel = _VirtualDom_attribute('rel');
var $elm$html$Html$Attributes$target = $elm$html$Html$Attributes$stringProperty('target');
var $elm$core$Basics$modBy = _Basics_modBy;
var $elm$core$Basics$round = _Basics_round;
var $author$project$Main$formatMemKb = function (kb) {
	if (kb >= 1024) {
		var mibTenths = $elm$core$Basics$round(kb / 102.4);
		var whole = (mibTenths / 10) | 0;
		var frac = A2($elm$core$Basics$modBy, 10, mibTenths);
		return $elm$core$String$fromInt(whole) + ('.' + ($elm$core$String$fromInt(frac) + ' MiB'));
	} else {
		return $elm$core$String$fromInt(kb) + ' KiB';
	}
};
var $author$project$Main$viewTelemetryRow = function (s) {
	var uplinkParts = A2(
		$elm$core$List$filterMap,
		$elm$core$Basics$identity,
		_List_fromArray(
			[
				s.bG,
				A2(
				$elm$core$Maybe$map,
				function (h) {
					return $elm$core$String$fromInt(h) + 'h';
				},
				s.bu),
				A2(
				$elm$core$Maybe$map,
				function (r) {
					return $elm$core$String$fromInt(r) + ' Mbps';
				},
				s.cz)
			]));
	var uplinkText = $elm$core$List$isEmpty(uplinkParts) ? '—' : A2($elm$core$String$join, ' · ', uplinkParts);
	var memText = function () {
		var _v2 = _Utils_Tuple2(s.c6, s.c7);
		if (!_v2.a.$) {
			if (!_v2.b.$) {
				var avail = _v2.a.a;
				var tot = _v2.b.a;
				return $author$project$Main$formatMemKb(avail) + (' / ' + $author$project$Main$formatMemKb(tot));
			} else {
				var avail = _v2.a.a;
				var _v3 = _v2.b;
				return $author$project$Main$formatMemKb(avail) + ' free';
			}
		} else {
			return '—';
		}
	}();
	var driftCell = function () {
		if (s.cG) {
			return A2(
				$elm$html$Html$div,
				_List_Nil,
				_List_fromArray(
					[
						A2(
						$elm$html$Html$span,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('pill pill-warn')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('drifted')
							])),
						$elm$core$List$isEmpty(s.bY) ? $elm$html$Html$text('') : A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('cell-note mono')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text(
								A2($elm$core$String$join, ', ', s.bY))
							]))
					]));
		} else {
			var _v1 = _Utils_Tuple2(s.cH, s.cP);
			if ((!_v1.a.$) && (!_v1.b.$)) {
				var actual = _v1.a.a;
				var expected = _v1.b.a;
				return A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('mono muted')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(
							'g' + ($elm$core$String$fromInt(actual) + ('/g' + $elm$core$String$fromInt(expected))))
						]));
			} else {
				return A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('muted')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('clean')
						]));
			}
		}
	}();
	return A2(
		$elm$html$Html$tr,
		_List_Nil,
		_List_fromArray(
			[
				A2(
				$elm$html$Html$td,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('mono')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text(s.c),
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('cell-note')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text(
								s.aM ? 'online' : 'offline')
							]))
					])),
				A2(
				$elm$html$Html$td,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('mono')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text(memText)
					])),
				A2(
				$elm$html$Html$td,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('mono')
					]),
				_List_fromArray(
					[
						(s.b7 > 0) ? A2(
						$elm$html$Html$span,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('pill pill-err')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text(
								$elm$core$String$fromInt(s.b7))
							])) : $elm$html$Html$text('0')
					])),
				A2(
				$elm$html$Html$td,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('mono')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text(uplinkText)
					])),
				A2(
				$elm$html$Html$td,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('mono')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text(
						$elm$core$String$fromInt(s.dw))
					])),
				A2(
				$elm$html$Html$td,
				_List_Nil,
				_List_fromArray(
					[driftCell])),
				A2(
				$elm$html$Html$td,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('mono')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text(
						$elm$core$String$fromInt(s.du)),
						function () {
						var _v0 = s.c2;
						if (!_v0.$) {
							var r = _v0.a;
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('cell-note')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text(r)
									]));
						} else {
							return $elm$html$Html$text('');
						}
					}()
					])),
				A2(
				$elm$html$Html$td,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('mono muted')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text(
						A2($elm$core$Maybe$withDefault, '—', s.cQ))
					]))
			]));
};
var $author$project$Main$viewHealthTab = function (model) {
	var isBusy = model.a > 0;
	var hasUnacked = function () {
		var _v3 = model.u;
		if (_v3.$ === 2) {
			var items = _v3.a;
			return A2(
				$elm$core$List$any,
				A2(
					$elm$core$Basics$composeL,
					$elm$core$Basics$not,
					function ($) {
						return $.bi;
					}),
				items);
		} else {
			return false;
		}
	}();
	return A2(
		$elm$html$Html$div,
		_List_Nil,
		_List_fromArray(
			[
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Alerts')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Alerts')
									])),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('head-actions')
									]),
								_List_fromArray(
									[
										A4($author$project$Main$viewToggle, model.N, 'Show acknowledged', $author$project$Main$ToggleShowAckedAlerts, isBusy),
										hasUnacked ? A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('button'),
												$elm$html$Html$Attributes$class('subtle-btn'),
												$elm$html$Html$Attributes$disabled(isBusy),
												$elm$html$Html$Events$onClick($author$project$Main$AckAllAlerts)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Ack all')
											])) : $elm$html$Html$text(''),
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('button'),
												$elm$html$Html$Attributes$class('text-link'),
												$elm$html$Html$Attributes$disabled(isBusy),
												$elm$html$Html$Events$onClick($author$project$Main$RefreshHealth)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Refresh')
											]))
									]))
							])),
						function () {
						var _v0 = model.u;
						switch (_v0.$) {
							case 0:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading alerts…')
										]));
							case 1:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading alerts…')
										]));
							case 3:
								var err = _v0.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							default:
								if (!_v0.a.b) {
									return A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('empty-line')
											]),
										_List_fromArray(
											[
												$elm$html$Html$text(
												model.N ? 'No alerts recorded.' : 'No active alerts.')
											]));
								} else {
									var items = _v0.a;
									return A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('table-wrap')
											]),
										_List_fromArray(
											[
												A2(
												$elm$html$Html$table,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('data-table')
													]),
												_List_fromArray(
													[
														A2(
														$elm$html$Html$thead,
														_List_Nil,
														_List_fromArray(
															[
																A2(
																$elm$html$Html$tr,
																_List_Nil,
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$th,
																		_List_Nil,
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Severity')
																			])),
																		A2(
																		$elm$html$Html$th,
																		_List_Nil,
																		_List_fromArray(
																			[
																				$elm$html$Html$text('WIRE')
																			])),
																		A2(
																		$elm$html$Html$th,
																		_List_Nil,
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Kind')
																			])),
																		A2(
																		$elm$html$Html$th,
																		_List_Nil,
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Message')
																			])),
																		A2(
																		$elm$html$Html$th,
																		_List_Nil,
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Time')
																			])),
																		A2(
																		$elm$html$Html$th,
																		_List_Nil,
																		_List_fromArray(
																			[
																				$elm$html$Html$text('')
																			]))
																	]))
															])),
														A2(
														$elm$html$Html$tbody,
														_List_Nil,
														A2(
															$elm$core$List$map,
															function (a) {
																var sevClass = function () {
																	var _v1 = $elm$core$String$toLower(a.ce);
																	switch (_v1) {
																		case 'critical':
																			return 'pill pill-err';
																		case 'error':
																			return 'pill pill-err';
																		case 'warning':
																			return 'pill pill-warn';
																		default:
																			return 'pill pill-info';
																	}
																}();
																return A2(
																	$elm$html$Html$tr,
																	_List_Nil,
																	_List_fromArray(
																		[
																			A2(
																			$elm$html$Html$td,
																			_List_Nil,
																			_List_fromArray(
																				[
																					A2(
																					$elm$html$Html$span,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$class(sevClass)
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text(a.ce)
																						]))
																				])),
																			A2(
																			$elm$html$Html$td,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('mono')
																				]),
																			_List_fromArray(
																				[
																					$elm$html$Html$text(a.c)
																				])),
																			A2(
																			$elm$html$Html$td,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('mono muted')
																				]),
																			_List_fromArray(
																				[
																					$elm$html$Html$text(a.y)
																				])),
																			A2(
																			$elm$html$Html$td,
																			_List_Nil,
																			_List_fromArray(
																				[
																					$elm$html$Html$text(a.a8)
																				])),
																			A2(
																			$elm$html$Html$td,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('mono muted')
																				]),
																			_List_fromArray(
																				[
																					$elm$html$Html$text(
																					$author$project$Main$shortTimestamp(a.a1))
																				])),
																			A2(
																			$elm$html$Html$td,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('actions-cell')
																				]),
																			_List_fromArray(
																				[
																					a.bi ? A2(
																					$elm$html$Html$span,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$class('muted mono')
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('acked')
																						])) : A2(
																					$elm$html$Html$button,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$type_('button'),
																							$elm$html$Html$Attributes$class('text-link'),
																							$elm$html$Html$Attributes$disabled(isBusy),
																							$elm$html$Html$Events$onClick(
																							$author$project$Main$AckAlert(a.c_))
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('Ack')
																						]))
																				]))
																		]));
															},
															items))
													]))
											]));
								}
						}
					}()
					])),
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Fleet telemetry')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Fleet Telemetry')
									])),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('head-actions')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$a,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('auth-link mono'),
												$elm$html$Html$Attributes$href('/metrics'),
												$elm$html$Html$Attributes$target('_blank'),
												$elm$html$Html$Attributes$rel('noopener noreferrer')
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Prometheus /metrics')
											])),
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('button'),
												$elm$html$Html$Attributes$class('subtle-btn'),
												$elm$html$Html$Attributes$disabled(isBusy),
												$elm$html$Html$Events$onClick($author$project$Main$CollectTelemetry)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Collect now')
											]))
									]))
							])),
						function () {
						var _v2 = model.O;
						switch (_v2.$) {
							case 0:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading telemetry…')
										]));
							case 1:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading telemetry…')
										]));
							case 3:
								var err = _v2.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							default:
								var payload = _v2.a;
								return $elm$core$List$isEmpty(payload.cg) ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('No telemetry snapshots collected yet.')
										])) : A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('table-wrap')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$table,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('data-table')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$thead,
													_List_Nil,
													_List_fromArray(
														[
															A2(
															$elm$html$Html$tr,
															_List_Nil,
															_List_fromArray(
																[
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('WIRE')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Memory')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('OOM')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Uplink / PHY')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('RSTP TCs')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Drift')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Rollbacks')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Firmware')
																		]))
																]))
														])),
													A2(
													$elm$html$Html$tbody,
													_List_Nil,
													A2($elm$core$List$map, $author$project$Main$viewTelemetryRow, payload.cg))
												]))
										]));
						}
					}()
					]))
			]));
};
var $author$project$Main$deviceUplinkSummary = function (maybeLive) {
	if (maybeLive.$ === 1) {
		return '—';
	} else {
		var live = maybeLive.a;
		var parts = A2(
			$elm$core$List$filterMap,
			$elm$core$Basics$identity,
			_List_fromArray(
				[
					_Utils_eq(
					live.b$,
					$elm$core$Maybe$Just(true)) ? $elm$core$Maybe$Just('root') : $elm$core$Maybe$Nothing,
					live.bG,
					A2(
					$elm$core$Maybe$map,
					function (h) {
						return $elm$core$String$fromInt(h) + (' hop' + $author$project$Main$plural(h));
					},
					live.bu)
				]));
		return $elm$core$List$isEmpty(parts) ? '—' : A2($elm$core$String$join, ' · ', parts);
	}
};
var $elm$html$Html$strong = _VirtualDom_node('strong');
var $elm$virtual_dom$VirtualDom$style = _VirtualDom_style;
var $elm$html$Html$Attributes$style = $elm$virtual_dom$VirtualDom$style;
var $author$project$Main$wireDisplayName = F2(
	function (name, wireId) {
		return $elm$core$String$isEmpty(
			$elm$core$String$trim(name)) ? wireId : name;
	});
var $author$project$Main$viewActiveDevicesSection = F2(
	function (wires, model) {
		var fabricWires = function () {
			var _v0 = model.m;
			if (_v0.$ === 2) {
				var fab = _v0.a;
				return fab.F;
			} else {
				return $elm$core$Dict$empty;
			}
		}();
		return A2(
			$elm$html$Html$section,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('section'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Active devices')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('section-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$h2,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-title')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Active Devices')
								]))
						])),
					$elm$core$List$isEmpty(wires) ? A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('empty-line')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('No active devices yet.')
						])) : A2(
					$elm$html$Html$div,
					_List_Nil,
					A2(
						$elm$core$List$map,
						function (w) {
							var metaParts = A2(
								$elm$core$List$filterMap,
								$elm$core$Basics$identity,
								_List_fromArray(
									[
										w.bm,
										A2(
										$elm$core$Maybe$map,
										function (p) {
											return 'WAN: ' + p;
										},
										w.ag)
									]));
							var live = A2($elm$core$Dict$get, w.c, fabricWires);
							var uplinkText = $author$project$Main$deviceUplinkSummary(live);
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('row')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('row-main')
											]),
										_List_fromArray(
											[
												A2(
												$elm$html$Html$div,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('row-title')
													]),
												_List_fromArray(
													[
														A2(
														$elm$html$Html$strong,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																A2($author$project$Main$wireDisplayName, w.d, w.c))
															])),
														((!$elm$core$String$isEmpty(w.d)) && (!_Utils_eq(w.d, w.c))) ? A2(
														$elm$html$Html$span,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('row-sub mono'),
																A2($elm$html$Html$Attributes$style, 'margin-left', '0.5rem')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(w.c)
															])) : $elm$html$Html$text('')
													])),
												$elm$core$List$isEmpty(metaParts) ? $elm$html$Html$text('') : A2(
												$elm$html$Html$div,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('row-sub mono')
													]),
												_List_fromArray(
													[
														$elm$html$Html$text(
														A2($elm$core$String$join, ' · ', metaParts))
													]))
											])),
										A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('row-meta mono')
											]),
										_List_fromArray(
											[
												(uplinkText === '—') ? $elm$html$Html$text('') : A2(
												$elm$html$Html$span,
												_List_Nil,
												_List_fromArray(
													[
														$elm$html$Html$text(uplinkText)
													])),
												w.aM ? A2(
												$elm$html$Html$span,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('pill pill-ok')
													]),
												_List_fromArray(
													[
														$elm$html$Html$text('online')
													])) : A2(
												$elm$html$Html$span,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('pill pill-info')
													]),
												_List_fromArray(
													[
														$elm$html$Html$text('offline')
													]))
											]))
									]));
						},
						wires))
				]));
	});
var $author$project$Main$SubmitCellular = {$: 73};
var $author$project$Main$ToggleCellEnabled = {$: 68};
var $author$project$Main$UpdateCellApn = function (a) {
	return {$: 70, a: a};
};
var $author$project$Main$UpdateCellDevice = function (a) {
	return {$: 69, a: a};
};
var $author$project$Main$UpdateCellMetric = function (a) {
	return {$: 72, a: a};
};
var $author$project$Main$UpdateCellMtu = function (a) {
	return {$: 71, a: a};
};
var $author$project$Main$viewCellularSection = function (model) {
	var isBusy = model.a > 0;
	var cf = model.am;
	return A2(
		$elm$html$Html$section,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('section'),
				A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Cellular')
			]),
		_List_fromArray(
			[
				A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section-head')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$h2,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-title')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('Cellular / 5G')
							]))
					])),
				A2(
				$elm$html$Html$form,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('form-grid'),
						$elm$html$Html$Events$onSubmit($author$project$Main$SubmitCellular),
						A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('detail-row')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$span,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('detail-key')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Uplink')
									])),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('option-group')
									]),
								_List_fromArray(
									[
										A4($author$project$Main$viewToggle, cf.e, 'Enable cellular uplink', $author$project$Main$ToggleCellEnabled, false)
									]))
							])),
						cf.e ? A2(
						$elm$html$Html$div,
						_List_Nil,
						_List_fromArray(
							[
								A9($author$project$Main$detailInputMono, 'cell-device', 'Device Path', cf.aa, '/sys/devices/...', $author$project$Main$UpdateCellDevice, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A9($author$project$Main$detailInputMono, 'cell-apn', 'APN', cf.ay, 'Optional (e.g. internet)', $author$project$Main$UpdateCellApn, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A9($author$project$Main$detailInputMono, 'cell-mtu', 'MTU', cf.aE, '1280', $author$project$Main$UpdateCellMtu, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'number'),
								A9($author$project$Main$detailInputMono, 'cell-metric', 'Metric', cf.ap, '30', $author$project$Main$UpdateCellMetric, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'number')
							])) : $elm$html$Html$text(''),
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('form-actions')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$span,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('row-sub')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text(
										cf.e ? 'Sysfs USB/modem path under /sys/devices/.' : '')
									])),
								A2(
								$elm$html$Html$button,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$type_('submit'),
										$elm$html$Html$Attributes$class('action-btn'),
										$elm$html$Html$Attributes$disabled(isBusy)
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Apply Cellular')
									]))
							]))
					]))
			]));
};
var $author$project$Main$AskRollback = function (a) {
	return {$: 39, a: a};
};
var $author$project$Main$CancelRollback = {$: 40};
var $author$project$Main$ConfirmRollback = function (a) {
	return {$: 41, a: a};
};
var $author$project$Main$RefreshIntentHistory = {$: 38};
var $author$project$Main$viewIntentHistorySection = F2(
	function (currentGen, model) {
		return A2(
			$elm$html$Html$section,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('section'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Intent history')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('section-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$h2,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-title')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Intent History & Rollback')
								])),
							A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('button'),
									$elm$html$Html$Attributes$class('text-link'),
									$elm$html$Html$Events$onClick($author$project$Main$RefreshIntentHistory),
									$elm$html$Html$Attributes$disabled(model.a > 0)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Refresh')
								]))
						])),
					function () {
					var _v0 = model.ao;
					switch (_v0.$) {
						case 0:
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('empty-line')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Click Refresh to load intent history.')
									]));
						case 1:
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('empty-line')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Loading intent history…')
									]));
						case 3:
							var err = _v0.a;
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('empty-line')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text(err)
									]));
						default:
							var gens = _v0.a;
							return $elm$core$List$isEmpty(gens) ? A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('empty-line')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('No intent generations recorded yet.')
									])) : A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('table-wrap')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$table,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('data-table')
											]),
										_List_fromArray(
											[
												A2(
												$elm$html$Html$thead,
												_List_Nil,
												_List_fromArray(
													[
														A2(
														$elm$html$Html$tr,
														_List_Nil,
														_List_fromArray(
															[
																A2(
																$elm$html$Html$th,
																_List_Nil,
																_List_fromArray(
																	[
																		$elm$html$Html$text('Gen')
																	])),
																A2(
																$elm$html$Html$th,
																_List_Nil,
																_List_fromArray(
																	[
																		$elm$html$Html$text('Created')
																	])),
																A2(
																$elm$html$Html$th,
																_List_Nil,
																_List_fromArray(
																	[
																		$elm$html$Html$text('Note')
																	])),
																A2(
																$elm$html$Html$th,
																_List_Nil,
																_List_fromArray(
																	[
																		$elm$html$Html$text('')
																	]))
															]))
													])),
												A2(
												$elm$html$Html$tbody,
												_List_Nil,
												A2(
													$elm$core$List$map,
													function (g) {
														var isCurrent = _Utils_eq(g.r, currentGen);
														var confirming = _Utils_eq(
															model.an,
															$elm$core$Maybe$Just(g.r));
														return A2(
															$elm$html$Html$tr,
															_List_Nil,
															_List_fromArray(
																[
																	A2(
																	$elm$html$Html$td,
																	_List_fromArray(
																		[
																			$elm$html$Html$Attributes$class('mono')
																		]),
																	_List_fromArray(
																		[
																			$elm$html$Html$text(
																			'gen ' + $elm$core$String$fromInt(g.r)),
																			isCurrent ? A2(
																			$elm$html$Html$span,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('pill pill-ok'),
																					A2($elm$html$Html$Attributes$style, 'margin-left', '0.45rem')
																				]),
																			_List_fromArray(
																				[
																					$elm$html$Html$text('current')
																				])) : $elm$html$Html$text('')
																		])),
																	A2(
																	$elm$html$Html$td,
																	_List_fromArray(
																		[
																			$elm$html$Html$Attributes$class('mono muted')
																		]),
																	_List_fromArray(
																		[
																			$elm$html$Html$text(
																			$author$project$Main$shortTimestamp(g.cI))
																		])),
																	A2(
																	$elm$html$Html$td,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text(
																			$elm$core$String$isEmpty(g.b4) ? '—' : g.b4),
																			$elm$core$String$isEmpty(g.bU) ? $elm$html$Html$text('') : A2(
																			$elm$html$Html$div,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('cell-note mono')
																				]),
																			_List_fromArray(
																				[
																					$elm$html$Html$text('by ' + g.bU)
																				]))
																		])),
																	A2(
																	$elm$html$Html$td,
																	_List_fromArray(
																		[
																			$elm$html$Html$Attributes$class('actions-cell')
																		]),
																	_List_fromArray(
																		[
																			isCurrent ? $elm$html$Html$text('') : (confirming ? A2(
																			$elm$html$Html$div,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$class('confirm-group')
																				]),
																			_List_fromArray(
																				[
																					A2(
																					$elm$html$Html$span,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$class('confirm-label')
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('Confirm rollback?')
																						])),
																					A2(
																					$elm$html$Html$button,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$type_('button'),
																							$elm$html$Html$Attributes$class('danger-btn'),
																							$elm$html$Html$Attributes$disabled(model.a > 0),
																							$elm$html$Html$Events$onClick(
																							$author$project$Main$ConfirmRollback(g.r))
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('Rollback')
																						])),
																					A2(
																					$elm$html$Html$button,
																					_List_fromArray(
																						[
																							$elm$html$Html$Attributes$type_('button'),
																							$elm$html$Html$Attributes$class('text-link'),
																							$elm$html$Html$Events$onClick($author$project$Main$CancelRollback)
																						]),
																					_List_fromArray(
																						[
																							$elm$html$Html$text('Cancel')
																						]))
																				])) : A2(
																			$elm$html$Html$button,
																			_List_fromArray(
																				[
																					$elm$html$Html$Attributes$type_('button'),
																					$elm$html$Html$Attributes$class('text-link danger'),
																					$elm$html$Html$Attributes$disabled(model.a > 0),
																					$elm$html$Html$Events$onClick(
																					$author$project$Main$AskRollback(g.r))
																				]),
																			_List_fromArray(
																				[
																					$elm$html$Html$text('Rollback')
																				])))
																		]))
																]));
													},
													gens))
											]))
									]));
					}
				}()
				]));
	});
var $author$project$Main$RefreshOverview = {$: 37};
var $author$project$Main$viewPendingDevicesSection = function (model) {
	var isBusy = model.a > 0;
	return A2(
		$elm$html$Html$section,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('section'),
				A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Pending devices')
			]),
		_List_fromArray(
			[
				A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section-head')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$h2,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-title')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('Pending Devices')
							])),
						A2(
						$elm$html$Html$button,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$type_('button'),
								$elm$html$Html$Attributes$class('text-link'),
								$elm$html$Html$Events$onClick($author$project$Main$RefreshOverview),
								$elm$html$Html$Attributes$disabled(isBusy)
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('Refresh')
							]))
					])),
				function () {
				var _v0 = model.m;
				switch (_v0.$) {
					case 0:
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Loading pending devices…')
								]));
					case 1:
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Loading pending devices…')
								]));
					case 3:
						var err = _v0.a;
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(err)
								]));
					default:
						var fab = _v0.a;
						return $elm$core$List$isEmpty(fab.a9) ? A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('No devices waiting for approval.')
								])) : A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('table-wrap')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$table,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('data-table')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$thead,
											_List_Nil,
											_List_fromArray(
												[
													A2(
													$elm$html$Html$tr,
													_List_Nil,
													_List_fromArray(
														[
															A2(
															$elm$html$Html$th,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text('WIRE')
																])),
															A2(
															$elm$html$Html$th,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text('Fingerprint')
																])),
															A2(
															$elm$html$Html$th,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text('Port')
																])),
															A2(
															$elm$html$Html$th,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text('Reported By')
																])),
															A2(
															$elm$html$Html$th,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text('')
																]))
														]))
												])),
											A2(
											$elm$html$Html$tbody,
											_List_Nil,
											A2(
												$elm$core$List$map,
												function (p) {
													return A2(
														$elm$html$Html$tr,
														_List_Nil,
														_List_fromArray(
															[
																A2(
																$elm$html$Html$td,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('mono')
																	]),
																_List_fromArray(
																	[
																		$elm$html$Html$text(p.c),
																		A2(
																		$elm$html$Html$div,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('cell-note')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$author$project$Main$shortTimestamp(p.b0))
																			]))
																	])),
																A2(
																$elm$html$Html$td,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('mono muted'),
																		$elm$html$Html$Attributes$title(p.bs)
																	]),
																_List_fromArray(
																	[
																		$elm$html$Html$text(
																		A2($author$project$Main$truncateStr, 18, p.bs))
																	])),
																A2(
																$elm$html$Html$td,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('mono')
																	]),
																_List_fromArray(
																	[
																		$elm$html$Html$text(
																		$author$project$Main$nonEmptyOrDash(p.b5))
																	])),
																A2(
																$elm$html$Html$td,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('mono muted')
																	]),
																_List_fromArray(
																	[
																		$elm$html$Html$text(
																		$author$project$Main$nonEmptyOrDash(p.cc))
																	])),
																A2(
																$elm$html$Html$td,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class('actions-cell')
																	]),
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$button,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$type_('button'),
																				$elm$html$Html$Attributes$class('action-btn'),
																				$elm$html$Html$Attributes$disabled(isBusy),
																				$elm$html$Html$Events$onClick(
																				$author$project$Main$ApproveWire(p.c))
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('Approve')
																			]))
																	]))
															]));
												},
												fab.a9))
										]))
								]));
				}
			}()
			]));
};
var $author$project$Main$SelectWire = function (a) {
	return {$: 6, a: a};
};
var $elm$html$Html$option = _VirtualDom_node('option');
var $elm$html$Html$select = _VirtualDom_node('select');
var $elm$html$Html$Attributes$selected = $elm$html$Html$Attributes$boolProperty('selected');
var $author$project$Main$ClusterTab = 6;
var $author$project$Main$FabricTab = 2;
var $author$project$Main$SelectTab = function (a) {
	return {$: 2, a: a};
};
var $author$project$Main$WifiTab = 1;
var $author$project$Main$pendingWireCount = function (state) {
	if (state.$ === 2) {
		var fab = state.a;
		return $elm$core$List$length(fab.a9);
	} else {
		return 0;
	}
};
var $author$project$Main$viewSummaryStrip = F2(
	function (snap, model) {
		var wires = $author$project$Main$allWires(snap);
		var wifiCountText = function () {
			var _v2 = model.i;
			switch (_v2.$) {
				case 2:
					var ns = _v2.a;
					return $elm$core$String$fromInt(
						$elm$core$List$length(ns.i));
				case 3:
					return '—';
				default:
					return '…';
			}
		}();
		var wifiCell = A2(
			$elm$html$Html$button,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$type_('button'),
					$elm$html$Html$Attributes$class('summary-cell'),
					$elm$html$Html$Events$onClick(
					$author$project$Main$SelectTab(1))
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-label')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('Wi-Fi Networks')
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-value')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(wifiCountText)
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-sub')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('configured')
						]))
				]));
		var pendingCount = $author$project$Main$pendingWireCount(model.m);
		var pendingCell = A2(
			$elm$html$Html$button,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$type_('button'),
					$elm$html$Html$Attributes$class('summary-cell'),
					$elm$html$Html$Events$onClick(
					$author$project$Main$SelectTab(
						model.k ? 2 : 0))
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-label')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('Pending Devices')
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class(
							(pendingCount > 0) ? 'summary-value warn' : 'summary-value')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(
							$elm$core$String$fromInt(pendingCount))
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-sub')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('awaiting approval')
						]))
				]));
		var connCount = $elm$core$List$length(snap.a4);
		var alertsCell = A2(
			$elm$html$Html$button,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$type_('button'),
					$elm$html$Html$Attributes$class('summary-cell'),
					$elm$html$Html$Events$onClick(
					$author$project$Main$SelectTab(5))
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-label')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('Alerts')
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class(
							(model.R > 0) ? 'summary-value err' : 'summary-value ok')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(
							$elm$core$String$fromInt(model.R))
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-sub')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('active')
						]))
				]));
		var activeCell = A2(
			$elm$html$Html$button,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$type_('button'),
					$elm$html$Html$Attributes$class('summary-cell'),
					$elm$html$Html$Events$onClick(
					$author$project$Main$SelectTab(
						model.k ? 2 : 0))
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-label')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('Active Devices')
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-value')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(
							$elm$core$String$fromInt(connCount) + ('/' + $elm$core$String$fromInt(
								$elm$core$List$length(wires))))
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-sub')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('online')
						]))
				]));
		var _v0 = function () {
			var _v1 = model.x;
			switch (_v1.$) {
				case 2:
					var c = _v1.a;
					return c.bp ? _Utils_Tuple3(
						$elm$core$String$fromInt(
							$elm$core$List$length(c.bh)) + ('/' + $elm$core$String$fromInt(c.a2.cl)),
						c.bO,
						c.b_ ? 'summary-value ok' : 'summary-value accent') : _Utils_Tuple3('standalone', 'single-node', 'summary-value');
				case 3:
					return _Utils_Tuple3('—', 'unavailable', 'summary-value');
				default:
					return _Utils_Tuple3('…', 'loading', 'summary-value');
			}
		}();
		var votersValue = _v0.a;
		var votersSub = _v0.b;
		var votersClass = _v0.c;
		var votersCell = A2(
			$elm$html$Html$button,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$type_('button'),
					$elm$html$Html$Attributes$class('summary-cell'),
					$elm$html$Html$Events$onClick(
					$author$project$Main$SelectTab(6))
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-label')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('Cluster Voters')
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class(votersClass)
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(votersValue)
						])),
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('summary-sub')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(votersSub)
						]))
				]));
		return model.k ? A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('summary-strip summary-strip-5'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Quick summary')
				]),
			_List_fromArray(
				[activeCell, pendingCell, wifiCell, alertsCell, votersCell])) : A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('summary-strip summary-strip-3'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Quick summary')
				]),
			_List_fromArray(
				[activeCell, pendingCell, wifiCell]));
	});
var $author$project$Main$viewSiteSummarySection = F6(
	function (gen, snap, maybeSite, wires, maybeWire, model) {
		var summaryParts = A2(
			$elm$core$List$filterMap,
			$elm$core$Basics$identity,
			_List_fromArray(
				[
					A2(
					$elm$core$Maybe$map,
					function (w) {
						return 'wan ' + w;
					},
					A2(
						$elm$core$Maybe$andThen,
						function ($) {
							return $.ag;
						},
						maybeWire)),
					A2(
					$elm$core$Maybe$map,
					function (l) {
						return 'lan ' + l;
					},
					A2(
						$elm$core$Maybe$andThen,
						function ($) {
							return $.aR;
						},
						maybeSite)),
					A2(
					$elm$core$Maybe$map,
					function (a) {
						return 'ap ' + a;
					},
					A2(
						$elm$core$Maybe$andThen,
						function ($) {
							return $.aL;
						},
						maybeSite))
				]));
		var summaryText = $elm$core$List$isEmpty(summaryParts) ? '—' : A2($elm$core$String$join, ' · ', summaryParts);
		var siteDisplay = function () {
			if (!maybeSite.$) {
				var s = maybeSite.a;
				return $elm$core$String$isEmpty(s.d) ? s.bz : (model.k ? (s.d + (' (' + (s.bz + ')'))) : s.d);
			} else {
				return snap.bz;
			}
		}();
		var showSelector = ($elm$core$List$length(wires) > 1) || ($elm$core$List$length(snap.a4) > 1);
		var boardText = A2(
			$elm$core$Maybe$withDefault,
			'—',
			A2(
				$elm$core$Maybe$andThen,
				function ($) {
					return $.bm;
				},
				maybeWire));
		return A2(
			$elm$html$Html$section,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('section'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Site summary')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('section-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$h2,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-title')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Site Summary')
								])),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('head-actions')
								]),
							_List_fromArray(
								[
									showSelector ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('wire-select-wrap')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$label,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$for('wire-select'),
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Router')
												])),
											A2(
											$elm$html$Html$select,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$id('wire-select'),
													$elm$html$Html$Attributes$class('wire-select mono'),
													$elm$html$Html$Attributes$value(model.p),
													$elm$html$Html$Events$onInput($author$project$Main$SelectWire)
												]),
											A2(
												$elm$core$List$map,
												function (w) {
													var suffix = w.aM ? '' : ' [offline]';
													var baseName = $elm$core$String$isEmpty(w.d) ? w.c : (w.d + (' (' + (w.c + ')')));
													return A2(
														$elm$html$Html$option,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$value(w.c),
																$elm$html$Html$Attributes$selected(
																_Utils_eq(w.c, model.p))
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																_Utils_ap(baseName, suffix))
															]));
												},
												wires))
										])) : $elm$html$Html$text(''),
									A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('button'),
											$elm$html$Html$Attributes$class('text-link'),
											$elm$html$Html$Events$onClick($author$project$Main$RefreshOverview),
											$elm$html$Html$Attributes$disabled(model.a > 0)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Refresh')
										]))
								]))
						])),
					A3($author$project$Main$detailStatic, 'Site', siteDisplay, 'mono'),
					A3(
					$author$project$Main$detailStatic,
					'Generation',
					'gen ' + $elm$core$String$fromInt(gen),
					'mono'),
					model.k ? A2(
					$elm$html$Html$div,
					_List_Nil,
					_List_fromArray(
						[
							A3(
							$author$project$Main$detailStatic,
							'Board',
							boardText,
							(boardText === '—') ? 'mono muted' : 'mono'),
							A3(
							$author$project$Main$detailStatic,
							'Config',
							summaryText,
							(summaryText === '—') ? 'mono muted' : 'mono')
						])) : $elm$html$Html$text(''),
					A2($author$project$Main$viewSummaryStrip, snap, model)
				]));
	});
var $author$project$Main$RefreshTailscale = {$: 58};
var $author$project$Main$SubmitTailscale = {$: 66};
var $author$project$Main$ToggleTsClearKey = {$: 65};
var $author$project$Main$ToggleTsEnabled = {$: 59};
var $author$project$Main$ToggleTsExit = {$: 62};
var $author$project$Main$ToggleTsRoutes = {$: 63};
var $author$project$Main$ToggleTsSsh = {$: 64};
var $author$project$Main$UpdateTsAuthKey = function (a) {
	return {$: 60, a: a};
};
var $author$project$Main$UpdateTsDomain = function (a) {
	return {$: 61, a: a};
};
var $author$project$Main$isSafeHttpUrl = function (raw) {
	var lower = $elm$core$String$toLower(
		$elm$core$String$trim(raw));
	return A2($elm$core$String$startsWith, 'http://', lower) || A2($elm$core$String$startsWith, 'https://', lower);
};
var $author$project$Main$viewTailscaleSection = F2(
	function (maybeSite, model) {
		var tf = model.X;
		var isBusy = model.a > 0;
		var cfg = A2(
			$elm$core$Maybe$andThen,
			function ($) {
				return $.ck;
			},
			maybeSite);
		var hasKey = A2(
			$elm$core$Maybe$withDefault,
			false,
			A2(
				$elm$core$Maybe$map,
				function ($) {
					return $.cU;
				},
				cfg));
		var routes = A2(
			$elm$core$Maybe$withDefault,
			_List_Nil,
			A2(
				$elm$core$Maybe$map,
				function ($) {
					return $.cr;
				},
				cfg));
		var tsView = function () {
			var _v1 = _Utils_Tuple2(cfg, model.av);
			switch (_v1.b.$) {
				case 0:
					if (_v1.a.$ === 1) {
						var _v2 = _v1.a;
						var _v3 = _v1.b;
						return {aj: $elm$core$Maybe$Nothing, aC: _List_Nil, aZ: 'detail-val mono muted', a_: 'Disabled'};
					} else {
						var _v5 = _v1.b;
						return {aj: $elm$core$Maybe$Nothing, aC: _List_Nil, aZ: 'detail-val mono muted', a_: 'Checking…'};
					}
				case 1:
					var _v6 = _v1.b;
					return {aj: $elm$core$Maybe$Nothing, aC: _List_Nil, aZ: 'detail-val mono muted', a_: 'Checking…'};
				case 3:
					if (_v1.a.$ === 1) {
						var _v4 = _v1.a;
						return {aj: $elm$core$Maybe$Nothing, aC: _List_Nil, aZ: 'detail-val mono muted', a_: 'Disabled'};
					} else {
						var err = _v1.b.a;
						return {aj: $elm$core$Maybe$Nothing, aC: _List_Nil, aZ: 'detail-val mono err', a_: err};
					}
				default:
					var live = _v1.b.a;
					var loginLink = (live.bI === 'NeedsLogin') ? A2(
						$elm$core$Maybe$andThen,
						function (u) {
							return $author$project$Main$isSafeHttpUrl(u) ? $elm$core$Maybe$Just(u) : $elm$core$Maybe$Nothing;
						},
						live.aj) : $elm$core$Maybe$Nothing;
					var hostPart = function () {
						var _v7 = live.cY;
						if (!_v7.$) {
							var h = _v7.a;
							return ' · ' + h;
						} else {
							return '';
						}
					}();
					var cls = (live.bI === 'Running') ? 'detail-val mono' : 'detail-val mono muted';
					return {
						aj: loginLink,
						aC: live.dD,
						aZ: cls,
						a_: _Utils_ap(live.bI, hostPart)
					};
			}
		}();
		return A2(
			$elm$html$Html$section,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('section'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Tailscale')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('section-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$h2,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-title')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Tailscale')
								])),
							A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('button'),
									$elm$html$Html$Attributes$class('text-link'),
									$elm$html$Html$Events$onClick($author$project$Main$RefreshTailscale),
									$elm$html$Html$Attributes$disabled(isBusy)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Refresh')
								]))
						])),
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('detail-row')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$span,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('detail-key')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('State')
								])),
							A2(
							$elm$html$Html$span,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class(tsView.aZ)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(tsView.a_)
								]))
						])),
					$elm$core$List$isEmpty(tsView.aC) ? $elm$html$Html$text('') : A3(
					$author$project$Main$detailStatic,
					'Addresses',
					A2($elm$core$String$join, ', ', tsView.aC),
					'mono'),
					function () {
					var _v0 = tsView.aj;
					if (!_v0.$) {
						var url = _v0.a;
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('detail-row')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-key')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Login')
										])),
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-val')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$a,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('auth-link'),
													$elm$html$Html$Attributes$href(url),
													$elm$html$Html$Attributes$target('_blank'),
													$elm$html$Html$Attributes$rel('noopener noreferrer')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(url)
												]))
										]))
								]));
					} else {
						return $elm$html$Html$text('');
					}
				}(),
					$elm$core$List$isEmpty(routes) ? $elm$html$Html$text('') : A3(
					$author$project$Main$detailStatic,
					'Routes',
					A2($elm$core$String$join, ', ', routes),
					'mono muted'),
					A2(
					$elm$html$Html$form,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('form-grid'),
							$elm$html$Html$Events$onSubmit($author$project$Main$SubmitTailscale),
							A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('detail-row')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-key')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Mesh')
										])),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('option-group')
										]),
									_List_fromArray(
										[
											A4($author$project$Main$viewToggle, tf.e, 'Enable Tailscale', $author$project$Main$ToggleTsEnabled, false)
										]))
								])),
							tf.e ? A2(
							$elm$html$Html$div,
							_List_Nil,
							_List_fromArray(
								[
									A9(
									$author$project$Main$detailInputMono,
									'ts-auth-key',
									'Auth Key',
									tf.ai,
									hasKey ? 'Key saved — leave blank to keep' : 'Optional (tskey-auth-...)',
									$author$project$Main$UpdateTsAuthKey,
									false,
									$elm$core$Maybe$Nothing,
									$elm$core$Maybe$Nothing,
									'password'),
									A9($author$project$Main$detailInputMono, 'ts-domain', 'Tailnet Domain', tf.a5, 'Optional (example.ts.net)', $author$project$Main$UpdateTsDomain, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-row')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Options')
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('option-group')
												]),
											_List_fromArray(
												[
													A4($author$project$Main$viewToggle, tf.aN, 'Advertise exit node', $author$project$Main$ToggleTsExit, false),
													A4($author$project$Main$viewToggle, tf.ah, 'Accept routes', $author$project$Main$ToggleTsRoutes, false),
													A4($author$project$Main$viewToggle, tf.at, 'Tailscale SSH', $author$project$Main$ToggleTsSsh, false),
													hasKey ? A4($author$project$Main$viewToggle, tf.Z, 'Clear saved key', $author$project$Main$ToggleTsClearKey, false) : $elm$html$Html$text('')
												]))
										]))
								])) : $elm$html$Html$text(''),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('form-actions')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('row-sub')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											(hasKey && (tf.e && (!tf.Z))) ? 'Auth key is stored and redacted.' : '')
										])),
									A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('submit'),
											$elm$html$Html$Attributes$class('action-btn'),
											$elm$html$Html$Attributes$disabled(isBusy)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Apply Tailscale')
										]))
								]))
						]))
				]));
	});
var $author$project$Main$ClearJoinForm = {$: 53};
var $author$project$Main$PickWifiNetwork = function (a) {
	return {$: 45, a: a};
};
var $author$project$Main$ScanWifi = {$: 43};
var $author$project$Main$SubmitJoinWifi = {$: 54};
var $author$project$Main$ToggleCaptivePortal = F3(
	function (a, b, c) {
		return {$: 56, a: a, b: b, c: c};
	});
var $author$project$Main$ToggleJoinPortal = {$: 52};
var $author$project$Main$ToggleJoinUntrusted = {$: 51};
var $author$project$Main$UpdateJoinBand = function (a) {
	return {$: 47, a: a};
};
var $author$project$Main$UpdateJoinBssid = function (a) {
	return {$: 50, a: a};
};
var $author$project$Main$UpdateJoinPassphrase = function (a) {
	return {$: 49, a: a};
};
var $author$project$Main$UpdateJoinSecurity = function (a) {
	return {$: 48, a: a};
};
var $author$project$Main$UpdateJoinSsid = function (a) {
	return {$: 46, a: a};
};
var $author$project$Main$detailInput = F9(
	function (inputId, labelText, val, placeholderText, onChange, isReq, maybeMinLen, maybeMaxLen, inputType) {
		return $author$project$Main$detailInputHelper('line-input')(inputId)(labelText)(val)(placeholderText)(onChange)(isReq)(maybeMinLen)(maybeMaxLen)(inputType);
	});
var $author$project$Main$detailSelect = F5(
	function (selectId, labelText, currentVal, onChange, options) {
		return A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('detail-row')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$label,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('detail-key'),
							$elm$html$Html$Attributes$for(selectId)
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(labelText)
						])),
					A2(
					$elm$html$Html$select,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$id(selectId),
							$elm$html$Html$Attributes$class('line-select mono'),
							$elm$html$Html$Attributes$value(currentVal),
							$elm$html$Html$Events$onInput(onChange)
						]),
					A2(
						$elm$core$List$map,
						function (_v0) {
							var v = _v0.a;
							var lbl = _v0.b;
							return A2(
								$elm$html$Html$option,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$value(v),
										$elm$html$Html$Attributes$selected(
										_Utils_eq(v, currentVal))
									]),
								_List_fromArray(
									[
										$elm$html$Html$text(lbl)
									]));
						},
						options))
				]));
	});
var $author$project$Main$viewUpstreamWifiSection = F2(
	function (maybeWire, model) {
		var uplinks = A2(
			$elm$core$Maybe$withDefault,
			_List_Nil,
			A2(
				$elm$core$Maybe$map,
				function ($) {
					return $.dJ;
				},
				maybeWire));
		var targetWireId = A2(
			$elm$core$Maybe$withDefault,
			model.p,
			A2(
				$elm$core$Maybe$map,
				function ($) {
					return $.c;
				},
				maybeWire));
		var jf = model.K;
		var isOpen = jf.g === 'none';
		var isBusy = model.a > 0;
		return A2(
			$elm$html$Html$section,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('section'),
					A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Upstream Wi-Fi')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('section-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$h2,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-title')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Upstream Wi-Fi')
								])),
							A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('button'),
									$elm$html$Html$Attributes$class('text-link'),
									$elm$html$Html$Events$onClick($author$project$Main$ScanWifi),
									$elm$html$Html$Attributes$disabled(isBusy)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Scan Wi-Fi')
								]))
						])),
					$elm$core$List$isEmpty(uplinks) ? A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('empty-line')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('No Wi-Fi STA uplink configured.')
						])) : A2(
					$elm$html$Html$div,
					_List_Nil,
					A2(
						$elm$core$List$map,
						function (u) {
							var parts = _Utils_ap(
								_List_fromArray(
									[u.d, u.aa, u.g]),
								_Utils_ap(
									function () {
										var _v0 = u.T;
										if (!_v0.$) {
											var b = _v0.a;
											return _List_fromArray(
												[b]);
										} else {
											return _List_Nil;
										}
									}(),
									u.aI ? _List_fromArray(
										['untrusted']) : _List_Nil));
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('row')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('row-main')
											]),
										_List_fromArray(
											[
												A2(
												$elm$html$Html$div,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('row-title')
													]),
												_List_fromArray(
													[
														$elm$html$Html$text(u.C)
													])),
												A2(
												$elm$html$Html$div,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('row-sub mono')
													]),
												_List_fromArray(
													[
														$elm$html$Html$text(
														A2($elm$core$String$join, ' · ', parts))
													]))
											])),
										A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('row-meta')
											]),
										_List_fromArray(
											[
												A4(
												$author$project$Main$viewToggle,
												u.al,
												'Captive portal mode',
												A3($author$project$Main$ToggleCaptivePortal, targetWireId, u.d, !u.al),
												isBusy)
											]))
									]));
						},
						uplinks)),
					A2(
					$elm$html$Html$h3,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('subsection-title')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$span,
							_List_Nil,
							_List_fromArray(
								[
									$elm$html$Html$text('Nearby Networks')
								]))
						])),
					function () {
					var _v1 = model.bP;
					if (_v1.$ === 1) {
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('empty-line')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Click Scan Wi-Fi to search nearby networks.')
								]));
					} else {
						if (!_v1.a.b) {
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('empty-line')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('No networks found.')
									]));
						} else {
							var nets = _v1.a;
							return A2(
								$elm$html$Html$div,
								_List_Nil,
								A2(
									$elm$core$List$map,
									function (net) {
										var selectedNet = _Utils_eq(
											jf.bQ,
											$author$project$Main$networkKey(net));
										return A2(
											$elm$html$Html$button,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$type_('button'),
													$elm$html$Html$Attributes$classList(
													_List_fromArray(
														[
															_Utils_Tuple2('row', true),
															_Utils_Tuple2('net-row', true),
															_Utils_Tuple2('selected', selectedNet)
														])),
													$elm$html$Html$Events$onClick(
													$author$project$Main$PickWifiNetwork(net))
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$div,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('row-main')
														]),
													_List_fromArray(
														[
															A2(
															$elm$html$Html$div,
															_List_fromArray(
																[
																	$elm$html$Html$Attributes$class('row-title')
																]),
															_List_fromArray(
																[
																	$elm$html$Html$text(net.C)
																])),
															A2(
															$elm$html$Html$div,
															_List_fromArray(
																[
																	$elm$html$Html$Attributes$class('row-sub mono')
																]),
															_List_fromArray(
																[
																	$elm$html$Html$text(
																	A2($elm$core$Maybe$withDefault, 'unknown', net.T) + (' · ch ' + $elm$core$String$fromInt(net.a3)))
																]))
														])),
													A2(
													$elm$html$Html$div,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('row-meta mono')
														]),
													_List_fromArray(
														[
															A2(
															$elm$html$Html$span,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text(net.Y)
																])),
															A2(
															$elm$html$Html$span,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text(net.g)
																])),
															A2(
															$elm$html$Html$strong,
															_List_Nil,
															_List_fromArray(
																[
																	$elm$html$Html$text(
																	$elm$core$String$fromInt(net.dy) + ' dBm')
																]))
														]))
												]));
									},
									nets));
						}
					}
				}(),
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('subsection-title')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$span,
							_List_Nil,
							_List_fromArray(
								[
									$elm$html$Html$text('Join Wi-Fi Network')
								])),
							A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('button'),
									$elm$html$Html$Attributes$class('text-link'),
									$elm$html$Html$Events$onClick($author$project$Main$ClearJoinForm)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Clear')
								]))
						])),
					A2(
					$elm$html$Html$form,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('form-grid'),
							$elm$html$Html$Events$onSubmit($author$project$Main$SubmitJoinWifi),
							A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
						]),
					_List_fromArray(
						[
							A9(
							$author$project$Main$detailInput,
							'join-ssid',
							'SSID',
							jf.C,
							'Network name',
							$author$project$Main$UpdateJoinSsid,
							true,
							$elm$core$Maybe$Nothing,
							$elm$core$Maybe$Just(32),
							'text'),
							A5(
							$author$project$Main$detailSelect,
							'join-band',
							'Band',
							jf.Y,
							$author$project$Main$UpdateJoinBand,
							_List_fromArray(
								[
									_Utils_Tuple2('5g', '5g'),
									_Utils_Tuple2('2g', '2g'),
									_Utils_Tuple2('6g', '6g')
								])),
							A5(
							$author$project$Main$detailSelect,
							'join-sec',
							'Security',
							jf.g,
							$author$project$Main$UpdateJoinSecurity,
							_List_fromArray(
								[
									_Utils_Tuple2('sae-mixed', 'sae-mixed'),
									_Utils_Tuple2('psk2', 'psk2'),
									_Utils_Tuple2('sae', 'sae'),
									_Utils_Tuple2('none', 'none (open)')
								])),
							isOpen ? $elm$html$Html$text('') : A9(
							$author$project$Main$detailInputMono,
							'join-pass',
							'Passphrase',
							jf.o,
							'8–63 characters',
							$author$project$Main$UpdateJoinPassphrase,
							true,
							$elm$core$Maybe$Just(8),
							$elm$core$Maybe$Just(63),
							'password'),
							A9($author$project$Main$detailInputMono, 'join-bssid', 'BSSID', jf.T, 'Optional (AA:BB:CC:DD:EE:FF)', $author$project$Main$UpdateJoinBssid, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('detail-row')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-key')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Options')
										])),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('option-group')
										]),
									_List_fromArray(
										[
											A4($author$project$Main$viewToggle, jf.aI, 'Untrusted upstream', $author$project$Main$ToggleJoinUntrusted, false),
											A4($author$project$Main$viewToggle, jf.al, 'Captive portal mode', $author$project$Main$ToggleJoinPortal, false)
										]))
								])),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('form-actions')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('row-sub')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											isOpen ? 'Open network — enable captive portal mode if a sign-in page is needed.' : '')
										])),
									A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('submit'),
											$elm$html$Html$Attributes$class('action-btn'),
											$elm$html$Html$Attributes$disabled(isBusy)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Join & apply')
										]))
								]))
						]))
				]));
	});
var $author$project$Main$viewOverviewTab = F3(
	function (gen, snap, model) {
		var wires = $author$project$Main$allWires(snap);
		var targetWire = A2($author$project$Main$findWire, model.p, wires);
		var site = $author$project$Main$activeSite(snap);
		return A2(
			$elm$html$Html$div,
			_List_Nil,
			_Utils_ap(
				_List_fromArray(
					[
						$author$project$Main$viewPendingDevicesSection(model),
						A2($author$project$Main$viewActiveDevicesSection, wires, model),
						A6($author$project$Main$viewSiteSummarySection, gen, snap, site, wires, targetWire, model)
					]),
				model.k ? _List_fromArray(
					[
						A2($author$project$Main$viewIntentHistorySection, gen, model),
						A2($author$project$Main$viewUpstreamWifiSection, targetWire, model),
						A2($author$project$Main$viewTailscaleSection, site, model),
						$author$project$Main$viewCellularSection(model)
					]) : _List_Nil));
	});
var $author$project$Main$RefreshRf = {$: 120};
var $author$project$Main$ReplanRf = function (a) {
	return {$: 121, a: a};
};
var $author$project$Main$viewRoamingSummarySection = function (roamingMap) {
	var entries = $elm$core$Dict$toList(roamingMap);
	return A2(
		$elm$html$Html$section,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('section'),
				A2($elm$html$Html$Attributes$attribute, 'aria-label', '802.11r/k/v Roaming Summary')
			]),
		_List_fromArray(
			[
				A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section-head')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$h2,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-title')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('802.11r / k / v Roaming Summary')
							]))
					])),
				$elm$core$List$isEmpty(entries) ? A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('empty-line')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text('No roaming summary available yet.')
					])) : A2(
				$elm$html$Html$div,
				_List_Nil,
				A2(
					$elm$core$List$map,
					function (_v0) {
						var wid = _v0.a;
						var ws = _v0.b;
						var bssRows = A2(
							$elm$core$List$concatMap,
							function (_v2) {
								var radio = _v2.a;
								var ssidMap = _v2.b;
								return A2(
									$elm$core$List$map,
									function (_v3) {
										var ssid = _v3.a;
										var bss = _v3.b;
										return _Utils_Tuple3(radio, ssid, bss);
									},
									$elm$core$Dict$toList(ssidMap));
							},
							$elm$core$Dict$toList(ws.cB));
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('roaming-card')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('subsection-title')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('mono')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(wid)
												])),
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('mono')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$span,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class(
															ws.cm ? 'pill pill-ok' : 'pill pill-info')
														]),
													_List_fromArray(
														[
															$elm$html$Html$text(
															ws.cm ? ('usteer on · ' + ($elm$core$String$fromInt(
																$elm$core$List$length(ws.bf)) + (' peer' + $author$project$Main$plural(
																$elm$core$List$length(ws.bf))))) : 'usteer off')
														]))
												]))
										])),
									((!$elm$core$List$isEmpty(ws.bS)) || (!$elm$core$List$isEmpty(ws.bf))) ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('row-sub mono'),
											A2($elm$html$Html$Attributes$style, 'padding', '0.4rem 0')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											A2(
												$elm$core$String$join,
												' · ',
												A2(
													$elm$core$List$filter,
													A2($elm$core$Basics$composeL, $elm$core$Basics$not, $elm$core$String$isEmpty),
													_List_fromArray(
														[
															$elm$core$List$isEmpty(ws.bS) ? '' : ('SSIDs: ' + A2($elm$core$String$join, ', ', ws.bS)),
															$elm$core$List$isEmpty(ws.bf) ? '' : ('Peers: ' + A2($elm$core$String$join, ', ', ws.bf))
														]))))
										])) : $elm$html$Html$text(''),
									$elm$core$List$isEmpty(bssRows) ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('No BSS entries.')
										])) : A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('table-wrap')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$table,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('data-table')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$thead,
													_List_Nil,
													_List_fromArray(
														[
															A2(
															$elm$html$Html$tr,
															_List_Nil,
															_List_fromArray(
																[
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Radio')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('SSID')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Mobility Domain')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('Key Mgmt')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('r0kh')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('r1kh')
																		])),
																	A2(
																	$elm$html$Html$th,
																	_List_Nil,
																	_List_fromArray(
																		[
																			$elm$html$Html$text('RRM')
																		]))
																]))
														])),
													A2(
													$elm$html$Html$tbody,
													_List_Nil,
													A2(
														$elm$core$List$map,
														function (_v1) {
															var radio = _v1.a;
															var ssid = _v1.b;
															var bss = _v1.c;
															return A2(
																$elm$html$Html$tr,
																_List_Nil,
																_List_fromArray(
																	[
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(radio)
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_Nil,
																		_List_fromArray(
																			[
																				$elm$html$Html$text(ssid),
																				A2(
																				$elm$html$Html$div,
																				_List_fromArray(
																					[
																						$elm$html$Html$Attributes$class('cell-note mono')
																					]),
																				_List_fromArray(
																					[
																						$elm$html$Html$text(bss.c4)
																					]))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(bss.c8)
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono muted')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(bss.dL)
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$elm$core$String$fromInt(bss.dn))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$elm$core$String$fromInt(bss.$7))
																			])),
																		A2(
																		$elm$html$Html$td,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('mono')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(
																				$elm$core$String$fromInt(bss.dv))
																			]))
																	]));
														},
														bssRows))
												]))
										]))
								]));
					},
					entries))
			]));
};
var $author$project$Main$viewRfTab = function (model) {
	var isBusy = model.a > 0;
	return A2(
		$elm$html$Html$div,
		_List_Nil,
		_List_fromArray(
			[
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'RF plan')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('RF Plan')
									])),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('head-actions')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('button'),
												$elm$html$Html$Attributes$class('text-link'),
												$elm$html$Html$Attributes$disabled(isBusy),
												$elm$html$Html$Events$onClick($author$project$Main$RefreshRf)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Refresh')
											])),
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('button'),
												$elm$html$Html$Attributes$class('subtle-btn'),
												$elm$html$Html$Attributes$disabled(isBusy),
												$elm$html$Html$Events$onClick(
												$author$project$Main$ReplanRf(false))
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Re-plan')
											])),
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('button'),
												$elm$html$Html$Attributes$class('danger-btn'),
												$elm$html$Html$Attributes$disabled(isBusy),
												$elm$html$Html$Events$onClick(
												$author$project$Main$ReplanRf(true))
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Force Re-plan')
											]))
									]))
							])),
						function () {
						var _v0 = model.ad;
						switch (_v0.$) {
							case 0:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading RF plan…')
										]));
							case 1:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading RF plan…')
										]));
							case 3:
								var err = _v0.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							default:
								var rf = _v0.a;
								return A2(
									$elm$html$Html$div,
									_List_Nil,
									_List_fromArray(
										[
											function () {
											var _v1 = rf.dh;
											if (_v1.$ === 1) {
												return A2(
													$elm$html$Html$div,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('empty-line')
														]),
													_List_fromArray(
														[
															$elm$html$Html$text('No RF plan computed yet. Click Re-plan to generate one.')
														]));
											} else {
												var plan = _v1.a;
												var rows = A2(
													$elm$core$List$concatMap,
													function (_v6) {
														var wid = _v6.a;
														var radios = _v6.b;
														return A2(
															$elm$core$List$map,
															function (_v7) {
																var rname = _v7.a;
																var assign = _v7.b;
																return _Utils_Tuple3(wid, rname, assign);
															},
															$elm$core$Dict$toList(radios));
													},
													$elm$core$Dict$toList(plan.cw));
												var bhText = function () {
													var _v3 = _Utils_Tuple2(plan.cy, plan.cx);
													if (!_v3.a.$) {
														if (!_v3.b.$) {
															var ch = _v3.a.a;
															var band = _v3.b.a;
															return 'ch ' + ($elm$core$String$fromInt(ch) + (' (' + (band + ')')));
														} else {
															var ch = _v3.a.a;
															var _v4 = _v3.b;
															return 'ch ' + $elm$core$String$fromInt(ch);
														}
													} else {
														if (!_v3.b.$) {
															var _v5 = _v3.a;
															var band = _v3.b.a;
															return band;
														} else {
															return '—';
														}
													}
												}();
												return A2(
													$elm$html$Html$div,
													_List_Nil,
													_List_fromArray(
														[
															A3(
															$author$project$Main$detailStatic,
															'Plan Version',
															'v' + $elm$core$String$fromInt(plan.cn),
															'mono'),
															A3(
															$author$project$Main$detailStatic,
															'Computed At',
															$author$project$Main$shortTimestamp(plan.cF),
															'mono muted'),
															A3($author$project$Main$detailStatic, 'Backhaul', bhText, 'mono'),
															A3(
															$author$project$Main$detailStatic,
															'Survey Reports',
															$elm$core$String$fromInt(
																$elm$core$List$length(rf.O)) + (' WIRE' + $author$project$Main$plural(
																$elm$core$List$length(rf.O))),
															'mono muted'),
															$elm$core$List$isEmpty(rows) ? A2(
															$elm$html$Html$div,
															_List_fromArray(
																[
																	$elm$html$Html$Attributes$class('empty-line')
																]),
															_List_fromArray(
																[
																	$elm$html$Html$text('No radio assignments in plan.')
																])) : A2(
															$elm$html$Html$div,
															_List_fromArray(
																[
																	$elm$html$Html$Attributes$class('table-wrap')
																]),
															_List_fromArray(
																[
																	A2(
																	$elm$html$Html$table,
																	_List_fromArray(
																		[
																			$elm$html$Html$Attributes$class('data-table')
																		]),
																	_List_fromArray(
																		[
																			A2(
																			$elm$html$Html$thead,
																			_List_Nil,
																			_List_fromArray(
																				[
																					A2(
																					$elm$html$Html$tr,
																					_List_Nil,
																					_List_fromArray(
																						[
																							A2(
																							$elm$html$Html$th,
																							_List_Nil,
																							_List_fromArray(
																								[
																									$elm$html$Html$text('WIRE')
																								])),
																							A2(
																							$elm$html$Html$th,
																							_List_Nil,
																							_List_fromArray(
																								[
																									$elm$html$Html$text('Radio')
																								])),
																							A2(
																							$elm$html$Html$th,
																							_List_Nil,
																							_List_fromArray(
																								[
																									$elm$html$Html$text('Channel')
																								])),
																							A2(
																							$elm$html$Html$th,
																							_List_Nil,
																							_List_fromArray(
																								[
																									$elm$html$Html$text('HT Mode')
																								])),
																							A2(
																							$elm$html$Html$th,
																							_List_Nil,
																							_List_fromArray(
																								[
																									$elm$html$Html$text('TX Power')
																								]))
																						]))
																				])),
																			A2(
																			$elm$html$Html$tbody,
																			_List_Nil,
																			A2(
																				$elm$core$List$map,
																				function (_v2) {
																					var wid = _v2.a;
																					var rname = _v2.b;
																					var a = _v2.c;
																					return A2(
																						$elm$html$Html$tr,
																						_List_Nil,
																						_List_fromArray(
																							[
																								A2(
																								$elm$html$Html$td,
																								_List_fromArray(
																									[
																										$elm$html$Html$Attributes$class('mono')
																									]),
																								_List_fromArray(
																									[
																										$elm$html$Html$text(wid)
																									])),
																								A2(
																								$elm$html$Html$td,
																								_List_fromArray(
																									[
																										$elm$html$Html$Attributes$class('mono')
																									]),
																								_List_fromArray(
																									[
																										$elm$html$Html$text(rname)
																									])),
																								A2(
																								$elm$html$Html$td,
																								_List_fromArray(
																									[
																										$elm$html$Html$Attributes$class('mono')
																									]),
																								_List_fromArray(
																									[
																										$elm$html$Html$text(
																										$elm$core$String$fromInt(a.a3))
																									])),
																								A2(
																								$elm$html$Html$td,
																								_List_fromArray(
																									[
																										$elm$html$Html$Attributes$class('mono muted')
																									]),
																								_List_fromArray(
																									[
																										$elm$html$Html$text(a.cZ)
																									])),
																								A2(
																								$elm$html$Html$td,
																								_List_fromArray(
																									[
																										$elm$html$Html$Attributes$class('mono')
																									]),
																								_List_fromArray(
																									[
																										$elm$html$Html$text(
																										$elm$core$String$fromInt(a.D) + ' dBm')
																									]))
																							]));
																				},
																				rows))
																		]))
																]))
														]));
											}
										}()
										]));
						}
					}()
					])),
				function () {
				var _v8 = model.ad;
				if (_v8.$ === 2) {
					var rf = _v8.a;
					return $author$project$Main$viewRoamingSummarySection(rf.dt);
				} else {
					return $elm$html$Html$text('');
				}
			}()
			]));
};
var $author$project$Main$SubmitSetup = {$: 35};
var $author$project$Main$ToggleSetupTsEnabled = {$: 29};
var $author$project$Main$ToggleSetupTsExit = {$: 32};
var $author$project$Main$ToggleSetupTsRoutes = {$: 33};
var $author$project$Main$ToggleSetupTsSsh = {$: 34};
var $author$project$Main$UpdateSetupApPassphrase = function (a) {
	return {$: 25, a: a};
};
var $author$project$Main$UpdateSetupApSecurity = function (a) {
	return {$: 26, a: a};
};
var $author$project$Main$UpdateSetupApSsid = function (a) {
	return {$: 24, a: a};
};
var $author$project$Main$UpdateSetupCellApn = function (a) {
	return {$: 28, a: a};
};
var $author$project$Main$UpdateSetupCellDevice = function (a) {
	return {$: 27, a: a};
};
var $author$project$Main$UpdateSetupCountry = function (a) {
	return {$: 21, a: a};
};
var $author$project$Main$UpdateSetupLanCidr = function (a) {
	return {$: 22, a: a};
};
var $author$project$Main$UpdateSetupRouterName = function (a) {
	return {$: 19, a: a};
};
var $author$project$Main$UpdateSetupSiteName = function (a) {
	return {$: 20, a: a};
};
var $author$project$Main$UpdateSetupTsDomain = function (a) {
	return {$: 31, a: a};
};
var $author$project$Main$UpdateSetupTsKey = function (a) {
	return {$: 30, a: a};
};
var $author$project$Main$UpdateSetupWanPort = function (a) {
	return {$: 23, a: a};
};
var $author$project$Main$viewSetupView = F2(
	function (snap, model) {
		var sf = model.aH;
		var isBusy = model.a > 0;
		var hintText = function () {
			var _v0 = snap.a4;
			if (!_v0.b) {
				return 'Waiting for local router agent to connect…';
			} else {
				var first = _v0.a;
				return 'Connected: ' + first;
			}
		}();
		return A2(
			$elm$html$Html$main_,
			_List_Nil,
			_List_fromArray(
				[
					A2(
					$elm$html$Html$section,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('section'),
							A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Initial setup')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-head')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$h2,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('section-title')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Initial Setup')
										]))
								])),
							A2(
							$elm$html$Html$form,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('form-grid'),
									$elm$html$Html$Events$onSubmit($author$project$Main$SubmitSetup),
									A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
								]),
							_List_fromArray(
								[
									A9(
									$author$project$Main$detailInput,
									'setup-router-name',
									'Router Name',
									sf.bx,
									'router',
									$author$project$Main$UpdateSetupRouterName,
									false,
									$elm$core$Maybe$Nothing,
									$elm$core$Maybe$Just(32),
									'text'),
									A9(
									$author$project$Main$detailInput,
									'setup-site-name',
									'Site Name',
									sf.bA,
									'travel',
									$author$project$Main$UpdateSetupSiteName,
									false,
									$elm$core$Maybe$Nothing,
									$elm$core$Maybe$Just(32),
									'text'),
									A9(
									$author$project$Main$detailInputMono,
									'setup-country',
									'Country',
									sf.bq,
									'US',
									$author$project$Main$UpdateSetupCountry,
									false,
									$elm$core$Maybe$Nothing,
									$elm$core$Maybe$Just(2),
									'text'),
									A9($author$project$Main$detailInputMono, 'setup-lan-cidr', 'LAN CIDR', sf.aR, 'Optional — derived 10.x.y.0/24 (default VLAN 1)', $author$project$Main$UpdateSetupLanCidr, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
									A9(
									$author$project$Main$detailInputMono,
									'setup-wan-port',
									'WAN Port',
									sf.ag,
									'Auto-detect (e.g. eth0)',
									$author$project$Main$UpdateSetupWanPort,
									false,
									$elm$core$Maybe$Nothing,
									$elm$core$Maybe$Just(16),
									'text'),
									A9(
									$author$project$Main$detailInput,
									'setup-ap-ssid',
									'Wi-Fi SSID',
									sf.aL,
									'Local network name',
									$author$project$Main$UpdateSetupApSsid,
									true,
									$elm$core$Maybe$Nothing,
									$elm$core$Maybe$Just(32),
									'text'),
									A9(
									$author$project$Main$detailInputMono,
									'setup-ap-pass',
									'Passphrase',
									sf.a0,
									'8–63 characters',
									$author$project$Main$UpdateSetupApPassphrase,
									true,
									$elm$core$Maybe$Just(8),
									$elm$core$Maybe$Just(63),
									'password'),
									A5(
									$author$project$Main$detailSelect,
									'setup-ap-sec',
									'Security',
									sf.bk,
									$author$project$Main$UpdateSetupApSecurity,
									_List_fromArray(
										[
											_Utils_Tuple2('sae-mixed', 'sae-mixed'),
											_Utils_Tuple2('psk2', 'psk2'),
											_Utils_Tuple2('sae', 'sae')
										])),
									A9($author$project$Main$detailInputMono, 'setup-cell-dev', 'Cellular Path', sf.bo, 'Optional (/sys/devices/...)', $author$project$Main$UpdateSetupCellDevice, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
									A9($author$project$Main$detailInputMono, 'setup-cell-apn', 'Cellular APN', sf.bn, 'Optional (e.g. internet)', $author$project$Main$UpdateSetupCellApn, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-row')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Tailscale')
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('option-group')
												]),
											_List_fromArray(
												[
													A4($author$project$Main$viewToggle, sf.P, 'Enable Tailscale', $author$project$Main$ToggleSetupTsEnabled, false)
												]))
										])),
									sf.P ? A2(
									$elm$html$Html$div,
									_List_Nil,
									_List_fromArray(
										[
											A9($author$project$Main$detailInputMono, 'setup-ts-key', 'Auth Key', sf.bc, 'Optional (tskey-auth-...)', $author$project$Main$UpdateSetupTsKey, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'password'),
											A9($author$project$Main$detailInputMono, 'setup-ts-domain', 'Tailnet Domain', sf.bD, 'Optional (example.ts.net)', $author$project$Main$UpdateSetupTsDomain, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-row')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$span,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('detail-key')
														]),
													_List_fromArray(
														[
															$elm$html$Html$text('Mesh Options')
														])),
													A2(
													$elm$html$Html$div,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('option-group')
														]),
													_List_fromArray(
														[
															A4($author$project$Main$viewToggle, sf.bd, 'Advertise exit node', $author$project$Main$ToggleSetupTsExit, false),
															A4($author$project$Main$viewToggle, sf.bb, 'Accept routes', $author$project$Main$ToggleSetupTsRoutes, false),
															A4($author$project$Main$viewToggle, sf.be, 'Tailscale SSH', $author$project$Main$ToggleSetupTsSsh, false)
														]))
												]))
										])) : $elm$html$Html$text(''),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('form-actions')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('row-sub mono')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(hintText)
												])),
											A2(
											$elm$html$Html$button,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$type_('submit'),
													$elm$html$Html$Attributes$class('action-btn'),
													$elm$html$Html$Attributes$disabled(isBusy)
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Initialize Router')
												]))
										]))
								]))
						]))
				]));
	});
var $author$project$Main$RfTab = 3;
var $author$project$Main$UpgradesTab = 4;
var $elm$html$Html$nav = _VirtualDom_node('nav');
var $author$project$Main$viewTabBar = function (model) {
	var tabBtn = F3(
		function (tab, labelText, maybeCount) {
			return A2(
				$elm$html$Html$button,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$type_('button'),
						$elm$html$Html$Attributes$classList(
						_List_fromArray(
							[
								_Utils_Tuple2('tab', true),
								_Utils_Tuple2(
								'active',
								_Utils_eq(model.S, tab))
							])),
						A2($elm$html$Html$Attributes$attribute, 'role', 'tab'),
						A2(
						$elm$html$Html$Attributes$attribute,
						'aria-selected',
						_Utils_eq(model.S, tab) ? 'true' : 'false'),
						$elm$html$Html$Events$onClick(
						$author$project$Main$SelectTab(tab))
					]),
				_List_fromArray(
					[
						$elm$html$Html$text(labelText),
						function () {
						if (!maybeCount.$) {
							var _v1 = maybeCount.a;
							var n = _v1.a;
							var isErr = _v1.b;
							return (n > 0) ? A2(
								$elm$html$Html$span,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$classList(
										_List_fromArray(
											[
												_Utils_Tuple2('tab-count', true),
												_Utils_Tuple2('err', isErr)
											]))
									]),
								_List_fromArray(
									[
										$elm$html$Html$text(
										'(' + ($elm$core$String$fromInt(n) + ')'))
									])) : $elm$html$Html$text('');
						} else {
							return $elm$html$Html$text('');
						}
					}()
					]));
		});
	var pendingCount = $author$project$Main$pendingWireCount(model.m);
	return A2(
		$elm$html$Html$nav,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('tabs'),
				A2($elm$html$Html$Attributes$attribute, 'role', 'tablist'),
				A2($elm$html$Html$Attributes$attribute, 'aria-label', 'HEAD sections')
			]),
		model.k ? _List_fromArray(
			[
				A3(tabBtn, 0, 'Overview', $elm$core$Maybe$Nothing),
				A3(tabBtn, 1, 'Wi-Fi', $elm$core$Maybe$Nothing),
				A3(
				tabBtn,
				2,
				'Fabric & Backhaul',
				$elm$core$Maybe$Just(
					_Utils_Tuple2(pendingCount, false))),
				A3(tabBtn, 3, 'RF & Roaming', $elm$core$Maybe$Nothing),
				A3(tabBtn, 4, 'Upgrades', $elm$core$Maybe$Nothing),
				A3(
				tabBtn,
				5,
				'Health & Alerts',
				$elm$core$Maybe$Just(
					_Utils_Tuple2(model.R, true))),
				A3(tabBtn, 6, 'Cluster', $elm$core$Maybe$Nothing)
			]) : _List_fromArray(
			[
				A3(
				tabBtn,
				0,
				'Overview',
				$elm$core$Maybe$Just(
					_Utils_Tuple2(pendingCount, false))),
				A3(tabBtn, 1, 'Wi-Fi', $elm$core$Maybe$Nothing)
			]));
};
var $author$project$Main$RefreshUpgrades = {$: 123};
var $author$project$Main$SubmitStartUpgrade = {$: 128};
var $author$project$Main$UpdateUpgradeAsuUrl = function (a) {
	return {$: 126, a: a};
};
var $author$project$Main$UpdateUpgradePackages = function (a) {
	return {$: 127, a: a};
};
var $author$project$Main$UpdateUpgradeRelease = function (a) {
	return {$: 125, a: a};
};
var $author$project$Main$AbortUpgrade = function (a) {
	return {$: 130, a: a};
};
var $elm$core$Basics$clamp = F3(
	function (low, high, number) {
		return (_Utils_cmp(number, low) < 0) ? low : ((_Utils_cmp(number, high) > 0) ? high : number);
	});
var $author$project$Main$viewUpgradeRun = F2(
	function (isBusy, run) {
		var stateLower = $elm$core$String$toLower(run.aY);
		var pillClass = function () {
			switch (stateLower) {
				case 'completed':
					return 'pill pill-ok';
				case 'succeeded':
					return 'pill pill-ok';
				case 'failed':
					return 'pill pill-err';
				case 'aborted':
					return 'pill pill-warn';
				case 'running':
					return 'pill pill-accent';
				default:
					return 'pill pill-info';
			}
		}();
		var pct = (run.bR <= 0) ? (((stateLower === 'completed') || (stateLower === 'succeeded')) ? 100 : 0) : A3(
			$elm$core$Basics$clamp,
			0,
			100,
			$elm$core$Basics$round((100.0 * run.bV) / run.bR));
		var fillClass = ((stateLower === 'completed') || (stateLower === 'succeeded')) ? 'progress-fill done' : (((stateLower === 'failed') || (stateLower === 'aborted')) ? 'progress-fill failed' : 'progress-fill');
		var active = $author$project$Main$isRunActive(run);
		return A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('run-card')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('run-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('run-title')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$strong,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(run.au)
										])),
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('mono muted')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(run.by)
										])),
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class(pillClass)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(run.aY)
										]))
								])),
							active ? A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('button'),
									$elm$html$Html$Attributes$class('danger-btn'),
									$elm$html$Html$Attributes$disabled(isBusy),
									$elm$html$Html$Events$onClick(
									$author$project$Main$AbortUpgrade(run.by))
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Abort')
								])) : $elm$html$Html$text('')
						])),
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('run-meta mono')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(
							'started ' + ($author$project$Main$shortTimestamp(run.ci) + function () {
								var _v0 = run.bZ;
								if (!_v0.$) {
									var f = _v0.a;
									return ' · finished ' + $author$project$Main$shortTimestamp(f);
								} else {
									return '';
								}
							}()))
						])),
					function () {
					var _v1 = run.bJ;
					if (!_v1.$) {
						var errText = _v1.a;
						return $elm$core$String$isEmpty(errText) ? $elm$html$Html$text('') : A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('cell-err mono')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(errText)
								]));
					} else {
						return $elm$html$Html$text('');
					}
				}(),
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('progress-row')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('progress-track')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class(fillClass),
											A2(
											$elm$html$Html$Attributes$style,
											'width',
											$elm$core$String$fromInt(pct) + '%')
										]),
									_List_Nil)
								])),
							A2(
							$elm$html$Html$span,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('progress-label')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(
									'wave ' + ($elm$core$String$fromInt(run.bV) + (' / ' + $elm$core$String$fromInt(run.bR))))
								]))
						])),
					$elm$core$List$isEmpty(run.F) ? $elm$html$Html$text('') : A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('table-wrap')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$table,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('data-table')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$thead,
									_List_Nil,
									_List_fromArray(
										[
											A2(
											$elm$html$Html$tr,
											_List_Nil,
											_List_fromArray(
												[
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('WIRE')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Wave')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('State')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Version')
														])),
													A2(
													$elm$html$Html$th,
													_List_Nil,
													_List_fromArray(
														[
															$elm$html$Html$text('Error')
														]))
												]))
										])),
									A2(
									$elm$html$Html$tbody,
									_List_Nil,
									A2(
										$elm$core$List$map,
										function (w) {
											var wState = $elm$core$String$toLower(w.aY);
											var wPill = function () {
												switch (wState) {
													case 'completed':
														return 'pill pill-ok';
													case 'succeeded':
														return 'pill pill-ok';
													case 'failed':
														return 'pill pill-err';
													case 'aborted':
														return 'pill pill-warn';
													case 'running':
														return 'pill pill-accent';
													default:
														return 'pill pill-info';
												}
											}();
											var versionText = function () {
												var _v3 = _Utils_Tuple2(w.cT, w.dE);
												if (!_v3.a.$) {
													if (!_v3.b.$) {
														var f = _v3.a.a;
														var t = _v3.b.a;
														return f + (' → ' + t);
													} else {
														var f = _v3.a.a;
														var _v4 = _v3.b;
														return f;
													}
												} else {
													if (!_v3.b.$) {
														var _v5 = _v3.a;
														var t = _v3.b.a;
														return '→ ' + t;
													} else {
														return '—';
													}
												}
											}();
											return A2(
												$elm$html$Html$tr,
												_List_Nil,
												_List_fromArray(
													[
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(w.c)
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(
																$elm$core$String$fromInt(w.dH))
															])),
														A2(
														$elm$html$Html$td,
														_List_Nil,
														_List_fromArray(
															[
																A2(
																$elm$html$Html$span,
																_List_fromArray(
																	[
																		$elm$html$Html$Attributes$class(wPill)
																	]),
																_List_fromArray(
																	[
																		$elm$html$Html$text(w.aY)
																	]))
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono muted')
															]),
														_List_fromArray(
															[
																$elm$html$Html$text(versionText)
															])),
														A2(
														$elm$html$Html$td,
														_List_fromArray(
															[
																$elm$html$Html$Attributes$class('mono')
															]),
														_List_fromArray(
															[
																function () {
																var _v2 = w.bJ;
																if (!_v2.$) {
																	var e = _v2.a;
																	return A2(
																		$elm$html$Html$span,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('cell-err')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text(e)
																			]));
																} else {
																	return A2(
																		$elm$html$Html$span,
																		_List_fromArray(
																			[
																				$elm$html$Html$Attributes$class('muted')
																			]),
																		_List_fromArray(
																			[
																				$elm$html$Html$text('—')
																			]));
																}
															}()
															]))
													]));
										},
										run.F))
								]))
						]))
				]));
	});
var $author$project$Main$viewUpgradesTab = function (model) {
	var uf = model.aK;
	var isBusy = model.a > 0;
	return A2(
		$elm$html$Html$div,
		_List_Nil,
		_List_fromArray(
			[
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Start rolling upgrade')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Start Rolling Upgrade')
									]))
							])),
						A2(
						$elm$html$Html$p,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-note')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('Images are verified against P-384 cosign signatures and rolled out deepest-first in waves (leaf WIREs before parents and root), pausing for a health gate after each wave.')
							])),
						A2(
						$elm$html$Html$form,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('form-grid'),
								$elm$html$Html$Events$onSubmit($author$project$Main$SubmitStartUpgrade),
								A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
							]),
						_List_fromArray(
							[
								A9($author$project$Main$detailInputMono, 'upg-release', 'Target Release', uf.au, 'e.g. 24.10.2', $author$project$Main$UpdateUpgradeRelease, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A9($author$project$Main$detailInputMono, 'upg-asu', 'ASU URL', uf.bl, 'Optional (default configured ASU server)', $author$project$Main$UpdateUpgradeAsuUrl, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A9($author$project$Main$detailInputMono, 'upg-pkgs', 'Packages', uf.bw, 'Optional, comma-separated', $author$project$Main$UpdateUpgradePackages, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('form-actions')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$span,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('row-sub')
											]),
										_List_fromArray(
											[
												$elm$html$Html$text(
												$author$project$Main$hasActiveUpgrade(model.E) ? 'Polling active upgrade every 3s…' : '')
											])),
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('submit'),
												$elm$html$Html$Attributes$class('action-btn'),
												$elm$html$Html$Attributes$disabled(isBusy)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Start Upgrade')
											]))
									]))
							]))
					])),
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Upgrade runs')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Upgrade Runs')
									])),
								A2(
								$elm$html$Html$button,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$type_('button'),
										$elm$html$Html$Attributes$class('text-link'),
										$elm$html$Html$Attributes$disabled(isBusy),
										$elm$html$Html$Events$onClick($author$project$Main$RefreshUpgrades)
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Refresh')
									]))
							])),
						function () {
						var _v0 = model.E;
						switch (_v0.$) {
							case 0:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading upgrade runs…')
										]));
							case 1:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading upgrade runs…')
										]));
							case 3:
								var err = _v0.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							default:
								if (!_v0.a.b) {
									return A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('empty-line')
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('No upgrade runs recorded.')
											]));
								} else {
									var runs = _v0.a;
									return A2(
										$elm$html$Html$div,
										_List_Nil,
										A2(
											$elm$core$List$map,
											$author$project$Main$viewUpgradeRun(isBusy),
											runs));
								}
						}
					}()
					]))
			]));
};
var $author$project$Main$OpenNewNetworkForm = function (a) {
	return {$: 76, a: a};
};
var $author$project$Main$RefreshNetworks = {$: 75};
var $author$project$Main$AskDeleteNetwork = function (a) {
	return {$: 96, a: a};
};
var $author$project$Main$CancelDeleteNetwork = {$: 97};
var $author$project$Main$ConfirmDeleteNetwork = function (a) {
	return {$: 98, a: a};
};
var $author$project$Main$OpenEditNetworkForm = function (a) {
	return {$: 77, a: a};
};
var $author$project$Main$formatBands = function (bands) {
	return $elm$core$List$isEmpty(bands) ? 'All bands' : A2(
		$elm$core$String$join,
		' / ',
		A2(
			$elm$core$List$map,
			function (b) {
				switch (b) {
					case '2g':
						return '2.4 GHz';
					case '5g':
						return '5 GHz';
					case '6g':
						return '6 GHz';
					default:
						var other = b;
						return other;
				}
			},
			bands));
};
var $author$project$Main$networkKindLabel = function (raw) {
	var _v0 = $author$project$Main$normalizeNetworkKind(raw);
	switch (_v0) {
		case 'iot':
			return 'IoT';
		case 'guest':
			return 'Guest';
		default:
			return 'Main';
	}
};
var $author$project$Main$powerDisplay = function (net) {
	var _v0 = net.D;
	if (!_v0.$) {
		var dbm = _v0.a;
		return 'Power: ' + ($elm$core$String$fromInt(dbm) + ' dBm');
	} else {
		var preset = function () {
			var _v1 = $elm$core$String$toLower(net.af);
			switch (_v1) {
				case 'low':
					return 'Low';
				case 'medium':
					return 'Medium';
				case 'high':
					return 'High';
				default:
					return 'Auto';
			}
		}();
		return 'Power: ' + preset;
	}
};
var $author$project$Main$securityLabel = function (sec) {
	switch (sec) {
		case 'sae-mixed':
			return 'WPA2 / WPA3';
		case 'sae':
			return 'WPA3 Personal';
		case 'psk2':
			return 'WPA2 Personal';
		case 'wpa3-mixed':
			return 'WPA2/WPA3 Enterprise';
		case 'wpa3':
			return 'WPA3 Enterprise';
		case 'wpa2':
			return 'WPA2 Enterprise';
		case 'none':
			return 'Open';
		default:
			var other = sec;
			return other;
	}
};
var $author$project$Main$viewNetworkCard = F5(
	function (expertMode, isBusy, isOnlyNetwork, confirmDelete, net) {
		var vlanBadgeText = (net.Q > 0) ? ('VLAN ' + $elm$core$String$fromInt(net.Q)) : 'Default VLAN';
		var vlanSubnetBadge = function () {
			var _v1 = net.c$;
			if (!_v1.$) {
				var subnet = _v1.a;
				return $elm$core$String$isEmpty(
					$elm$core$String$trim(subnet)) ? vlanBadgeText : (vlanBadgeText + (' · ' + subnet));
			} else {
				return vlanBadgeText;
			}
		}();
		var portChips = A2(
			$elm$core$List$map,
			function (ap) {
				var labelWire = $elm$core$String$isEmpty(ap.co) ? ap.c : ap.co;
				return A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('chip')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(labelWire + (': ' + ap.aG))
						]));
			},
			net.cv);
		var kind = $author$project$Main$normalizeNetworkKind(net.y);
		var policyTags = function () {
			switch (kind) {
				case 'iot':
					return A2(
						$elm$core$List$filterMap,
						$elm$core$Basics$identity,
						_List_fromArray(
							[
								net.v ? $elm$core$Maybe$Just(
								A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('policy-tag')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Main → IoT')
										]))) : $elm$core$Maybe$Nothing,
								net.w ? $elm$core$Maybe$Just(
								A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('policy-tag')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('mDNS')
										]))) : $elm$core$Maybe$Nothing,
								(!net.n) ? $elm$core$Maybe$Just(
								A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('policy-tag policy-local-only')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Local only')
										]))) : $elm$core$Maybe$Nothing
							]));
				case 'guest':
					return A2(
						$elm$core$List$filterMap,
						$elm$core$Basics$identity,
						_List_fromArray(
							[
								$elm$core$Maybe$Just(
								net.n ? A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('policy-tag')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Internet only')
										])) : A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('policy-tag policy-local-only')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Local only')
										]))),
								net.s ? $elm$core$Maybe$Just(
								A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('policy-tag')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Clients isolated')
										]))) : $elm$core$Maybe$Nothing
							]));
				default:
					return (!net.n) ? _List_fromArray(
						[
							A2(
							$elm$html$Html$span,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('policy-tag policy-local-only')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Local only')
								]))
						]) : _List_Nil;
			}
		}();
		var isConfirming = _Utils_eq(
			confirmDelete,
			$elm$core$Maybe$Just(net.d));
		return A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('wifi-card')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('wifi-card-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('wifi-card-main')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('wifi-card-title')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$strong,
											_List_Nil,
											_List_fromArray(
												[
													$elm$html$Html$text(net.d)
												])),
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('pill pill-kind-' + kind)
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(
													$author$project$Main$networkKindLabel(kind))
												]))
										])),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('wifi-card-meta')
										]),
									_Utils_ap(
										_List_fromArray(
											[
												A2(
												$elm$html$Html$span,
												_List_Nil,
												_List_fromArray(
													[
														$elm$html$Html$text(
														$author$project$Main$securityLabel(net.g))
													])),
												A2(
												$elm$html$Html$span,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$class('mono')
													]),
												_List_fromArray(
													[
														$elm$html$Html$text(
														$author$project$Main$powerDisplay(net))
													]))
											]),
										policyTags)),
									expertMode ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('wifi-card-badges')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('pill pill-info')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(vlanSubnetBadge)
												])),
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('pill pill-info')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(
													$author$project$Main$formatBands(net.A))
												])),
											net.s ? A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('pill pill-warn')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Isolated')
												])) : $elm$html$Html$text('')
										])) : $elm$html$Html$text(''),
									$elm$core$List$isEmpty(portChips) ? $elm$html$Html$text('') : A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('wifi-chips')
										]),
									portChips)
								])),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('wifi-card-actions')
								]),
							_List_fromArray(
								[
									isConfirming ? A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('confirm-group')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('confirm-label')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Delete network?')
												])),
											A2(
											$elm$html$Html$button,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$type_('button'),
													$elm$html$Html$Attributes$class('danger-btn'),
													$elm$html$Html$Attributes$disabled(isBusy),
													$elm$html$Html$Events$onClick(
													$author$project$Main$ConfirmDeleteNetwork(net.d))
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Delete')
												])),
											A2(
											$elm$html$Html$button,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$type_('button'),
													$elm$html$Html$Attributes$class('text-link'),
													$elm$html$Html$Events$onClick($author$project$Main$CancelDeleteNetwork)
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Cancel')
												]))
										])) : A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('inline-actions')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$button,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$type_('button'),
													$elm$html$Html$Attributes$class('text-link'),
													$elm$html$Html$Attributes$disabled(isBusy),
													$elm$html$Html$Events$onClick(
													$author$project$Main$OpenEditNetworkForm(net))
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Edit')
												])),
											A2(
											$elm$html$Html$button,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$type_('button'),
													$elm$html$Html$Attributes$class('text-link danger'),
													$elm$html$Html$Attributes$disabled(isBusy || isOnlyNetwork),
													$elm$html$Html$Attributes$title(
													isOnlyNetwork ? 'At least one Wi-Fi network must remain configured.' : 'Delete this Wi-Fi network'),
													$elm$html$Html$Events$onClick(
													$author$project$Main$AskDeleteNetwork(net.d))
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Delete')
												]))
										]))
								]))
						]))
				]));
	});
var $author$project$Main$CancelNetworkForm = {$: 78};
var $author$project$Main$SubmitNetworkForm = {$: 94};
var $author$project$Main$ToggleNetworkAllowFromMain = {$: 93};
var $author$project$Main$ToggleNetworkBand = function (a) {
	return {$: 88, a: a};
};
var $author$project$Main$ToggleNetworkInternet = {$: 91};
var $author$project$Main$ToggleNetworkIsolate = {$: 90};
var $author$project$Main$ToggleNetworkMdnsReflect = {$: 92};
var $author$project$Main$UpdateNetworkKind = function (a) {
	return {$: 79, a: a};
};
var $author$project$Main$UpdateNetworkName = function (a) {
	return {$: 80, a: a};
};
var $author$project$Main$UpdateNetworkPassphrase = function (a) {
	return {$: 82, a: a};
};
var $author$project$Main$UpdateNetworkRadiusPort = function (a) {
	return {$: 84, a: a};
};
var $author$project$Main$UpdateNetworkRadiusSecret = function (a) {
	return {$: 85, a: a};
};
var $author$project$Main$UpdateNetworkRadiusServer = function (a) {
	return {$: 83, a: a};
};
var $author$project$Main$UpdateNetworkSecurity = function (a) {
	return {$: 81, a: a};
};
var $author$project$Main$UpdateNetworkTxpower = function (a) {
	return {$: 86, a: a};
};
var $author$project$Main$UpdateNetworkTxpowerDbm = function (a) {
	return {$: 87, a: a};
};
var $author$project$Main$UpdateNetworkVlan = function (a) {
	return {$: 89, a: a};
};
var $author$project$Main$networkKindSummary = function (raw) {
	var _v0 = $author$project$Main$normalizeNetworkKind(raw);
	switch (_v0) {
		case 'iot':
			return 'Smart home — isolated VLAN; Main can reach IoT and AirPlay/HomeKit/Cast discovery works automatically, while IoT cannot reach Main.';
		case 'guest':
			return 'Guest hotspot — Internet only; blocked from all local networks and isolated from other guests on Wi-Fi and Ethernet.';
		default:
			return 'Trusted network — full local and Internet access; can reach IoT devices.';
	}
};
var $author$project$Main$viewNetworkForm = F3(
	function (expertMode, isBusy, f) {
		var kind = $author$project$Main$normalizeNetworkKind(f.y);
		var kindButton = F2(
			function (value, labelText) {
				var isActive = _Utils_eq(kind, value);
				return A2(
					$elm$html$Html$button,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$type_('button'),
							$elm$html$Html$Attributes$classList(
							_List_fromArray(
								[
									_Utils_Tuple2('kind-btn', true),
									_Utils_Tuple2('kind-' + value, true),
									_Utils_Tuple2('active', isActive)
								])),
							A2(
							$elm$html$Html$Attributes$attribute,
							'aria-pressed',
							isActive ? 'true' : 'false'),
							$elm$html$Html$Events$onClick(
							$author$project$Main$UpdateNetworkKind(value))
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(labelText)
						]));
			});
		var namePlaceholder = function () {
			switch (kind) {
				case 'iot':
					return 'e.g. Home IoT';
				case 'guest':
					return 'e.g. Home Guest';
				default:
					return 'e.g. Home Wi-Fi';
			}
		}();
		var isEditing = !_Utils_eq(f.aT, $elm$core$Maybe$Nothing);
		var passPlaceholder = (isEditing && f.aA) ? 'Leave blank to keep current' : '8–63 characters';
		var passRequired = !(isEditing && f.aA);
		var secretPlaceholder = (isEditing && f.aB) ? 'Leave blank to keep current' : 'RADIUS shared secret';
		var secretRequired = !(isEditing && f.aB);
		var headingText = function () {
			var _v0 = f.aT;
			if (!_v0.$) {
				var orig = _v0.a;
				return 'Edit Wi-Fi Network — ' + orig;
			} else {
				switch (kind) {
					case 'iot':
						return 'Add IoT Network';
					case 'guest':
						return 'Add Guest Network';
					default:
						return 'Add Wi-Fi Network';
				}
			}
		}();
		return A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('network-form-panel')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('network-form-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$h3,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('section-title')
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(headingText)
								])),
							A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('button'),
									$elm$html$Html$Attributes$class('text-link'),
									$elm$html$Html$Events$onClick($author$project$Main$CancelNetworkForm)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Cancel')
								]))
						])),
					A2(
					$elm$html$Html$form,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('form-grid'),
							$elm$html$Html$Events$onSubmit($author$project$Main$SubmitNetworkForm),
							A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('detail-row')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-key')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Network Type')
										])),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-val')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('kind-picker'),
													A2($elm$html$Html$Attributes$attribute, 'role', 'group'),
													A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Network type')
												]),
											_List_fromArray(
												[
													A2(kindButton, 'main', 'Main'),
													A2(kindButton, 'iot', 'IoT'),
													A2(kindButton, 'guest', 'Guest')
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('kind-summary kind-summary-' + kind)
												]),
											_List_fromArray(
												[
													$elm$html$Html$text(
													$author$project$Main$networkKindSummary(kind))
												]))
										]))
								])),
							A9(
							$author$project$Main$detailInput,
							'net-name',
							'Network Name (SSID)',
							f.d,
							namePlaceholder,
							$author$project$Main$UpdateNetworkName,
							true,
							$elm$core$Maybe$Nothing,
							$elm$core$Maybe$Just(32),
							'text'),
							A5(
							$author$project$Main$detailSelect,
							'net-sec',
							'Security',
							f.g,
							$author$project$Main$UpdateNetworkSecurity,
							_List_fromArray(
								[
									_Utils_Tuple2('sae-mixed', 'WPA2 / WPA3 (Recommended)'),
									_Utils_Tuple2('sae', 'WPA3 Personal'),
									_Utils_Tuple2('psk2', 'WPA2 Personal'),
									_Utils_Tuple2('wpa3-mixed', 'WPA2 / WPA3 Enterprise (802.1X)'),
									_Utils_Tuple2('wpa3', 'WPA3 Enterprise (802.1X)'),
									_Utils_Tuple2('wpa2', 'WPA2 Enterprise (802.1X)'),
									_Utils_Tuple2('none', 'Open (No password)')
								])),
							$author$project$Main$isPskSecurity(f.g) ? A9(
							$author$project$Main$detailInputMono,
							'net-pass',
							'Password',
							f.o,
							passPlaceholder,
							$author$project$Main$UpdateNetworkPassphrase,
							passRequired,
							$elm$core$Maybe$Nothing,
							$elm$core$Maybe$Just(63),
							'password') : ($author$project$Main$isEnterpriseSecurity(f.g) ? A2(
							$elm$html$Html$div,
							_List_Nil,
							_List_fromArray(
								[
									A9($author$project$Main$detailInputMono, 'net-radius-server', 'RADIUS Server', f.as, '192.0.2.10 or radius.example.com', $author$project$Main$UpdateNetworkRadiusServer, true, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'text'),
									A9($author$project$Main$detailInputMono, 'net-radius-port', 'RADIUS Port', f.M, '1812', $author$project$Main$UpdateNetworkRadiusPort, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'number'),
									A9(
									$author$project$Main$detailInputMono,
									'net-radius-secret',
									'RADIUS Secret',
									f.ar,
									secretPlaceholder,
									$author$project$Main$UpdateNetworkRadiusSecret,
									secretRequired,
									$elm$core$Maybe$Nothing,
									$elm$core$Maybe$Just(128),
									'password')
								])) : $elm$html$Html$text('')),
							A5(
							$author$project$Main$detailSelect,
							'net-txpower',
							'Transmit Power',
							f.af,
							$author$project$Main$UpdateNetworkTxpower,
							_List_fromArray(
								[
									_Utils_Tuple2('auto', 'Auto'),
									_Utils_Tuple2('low', 'Low'),
									_Utils_Tuple2('medium', 'Medium'),
									_Utils_Tuple2('high', 'High')
								])),
							expertMode ? A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('network-form-expert')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-row')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Internet Access')
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('option-group')
												]),
											_List_fromArray(
												[
													A4($author$project$Main$viewToggle, f.n, 'Allow Internet access', $author$project$Main$ToggleNetworkInternet, false)
												]))
										])),
									(kind === 'iot') ? A2(
									$elm$html$Html$div,
									_List_Nil,
									_List_fromArray(
										[
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-row')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$span,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('detail-key')
														]),
													_List_fromArray(
														[
															$elm$html$Html$text('mDNS Discovery')
														])),
													A2(
													$elm$html$Html$div,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('option-group')
														]),
													_List_fromArray(
														[
															A4($author$project$Main$viewToggle, f.w, 'mDNS discovery (AirPlay / HomeKit / Cast)', $author$project$Main$ToggleNetworkMdnsReflect, false)
														]))
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-row')
												]),
											_List_fromArray(
												[
													A2(
													$elm$html$Html$span,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('detail-key')
														]),
													_List_fromArray(
														[
															$elm$html$Html$text('Inter-VLAN Access')
														])),
													A2(
													$elm$html$Html$div,
													_List_fromArray(
														[
															$elm$html$Html$Attributes$class('option-group')
														]),
													_List_fromArray(
														[
															A4($author$project$Main$viewToggle, f.v, 'Allow Main → IoT access', $author$project$Main$ToggleNetworkAllowFromMain, false)
														]))
												]))
										])) : $elm$html$Html$text(''),
									A9($author$project$Main$detailInputMono, 'net-txpower-dbm', 'Exact Power (dBm)', f.D, 'Optional (1–30, overrides preset)', $author$project$Main$UpdateNetworkTxpowerDbm, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'number'),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-row')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Bands')
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('option-group')
												]),
											_List_fromArray(
												[
													A4(
													$author$project$Main$viewToggle,
													A2($elm$core$List$member, '2g', f.A),
													'2.4 GHz (2g)',
													$author$project$Main$ToggleNetworkBand('2g'),
													false),
													A4(
													$author$project$Main$viewToggle,
													A2($elm$core$List$member, '5g', f.A),
													'5 GHz (5g)',
													$author$project$Main$ToggleNetworkBand('5g'),
													false),
													A4(
													$author$project$Main$viewToggle,
													A2($elm$core$List$member, '6g', f.A),
													'6 GHz (6g)',
													$author$project$Main$ToggleNetworkBand('6g'),
													false)
												]))
										])),
									A9($author$project$Main$detailInputMono, 'net-vlan', 'VLAN ID', f.Q, 'Optional (2–4094, auto-assigned if blank)', $author$project$Main$UpdateNetworkVlan, false, $elm$core$Maybe$Nothing, $elm$core$Maybe$Nothing, 'number'),
									A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('detail-row')
										]),
									_List_fromArray(
										[
											A2(
											$elm$html$Html$span,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('detail-key')
												]),
											_List_fromArray(
												[
													$elm$html$Html$text('Client Isolation')
												])),
											A2(
											$elm$html$Html$div,
											_List_fromArray(
												[
													$elm$html$Html$Attributes$class('option-group')
												]),
											_List_fromArray(
												[
													A4($author$project$Main$viewToggle, f.s, 'Isolate clients from each other', $author$project$Main$ToggleNetworkIsolate, false)
												]))
										]))
								])) : $elm$html$Html$text(''),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('form-actions')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('button'),
											$elm$html$Html$Attributes$class('subtle-btn'),
											$elm$html$Html$Events$onClick($author$project$Main$CancelNetworkForm),
											$elm$html$Html$Attributes$disabled(isBusy)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Cancel')
										])),
									A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('submit'),
											$elm$html$Html$Attributes$class('action-btn'),
											$elm$html$Html$Attributes$disabled(isBusy)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Save')
										]))
								]))
						]))
				]));
	});
var $author$project$Main$AssignNetworkPort = F3(
	function (a, b, c) {
		return {$: 100, a: a, b: b, c: c};
	});
var $author$project$Main$SubmitManualPort = function (a) {
	return {$: 103, a: a};
};
var $author$project$Main$UpdateManualPortName = F2(
	function (a, b) {
		return {$: 101, a: a, b: b};
	});
var $author$project$Main$UpdateManualPortNetwork = F2(
	function (a, b) {
		return {$: 102, a: a, b: b};
	});
var $author$project$Main$portsForWire = function (wire) {
	var assignedKeys = $elm$core$Dict$keys(wire.b9);
	var extras = A2(
		$elm$core$List$filter,
		function (p) {
			return !A2($elm$core$List$member, p, wire.bH);
		},
		assignedKeys);
	return _Utils_ap(wire.bH, extras);
};
var $author$project$Main$viewWirePortsCard = F5(
	function (isBusy, networks, manualInputs, manualNetworks, wire) {
		var ports = $author$project$Main$portsForWire(wire);
		var networkOptions = function (currentVal) {
			return A2(
				$elm$core$List$cons,
				A2(
					$elm$html$Html$option,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$value(''),
							$elm$html$Html$Attributes$selected(currentVal === '')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('Default / Unassigned')
						])),
				A2(
					$elm$core$List$map,
					function (net) {
						return A2(
							$elm$html$Html$option,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$value(net.d),
									$elm$html$Html$Attributes$selected(
									_Utils_eq(currentVal, net.d))
								]),
							_List_fromArray(
								[
									$elm$html$Html$text(net.d)
								]));
					},
					networks));
		};
		var manualPort = A2(
			$elm$core$Maybe$withDefault,
			'',
			A2($elm$core$Dict$get, wire.c, manualInputs));
		var manualNet = A2(
			$elm$core$Maybe$withDefault,
			'',
			A2($elm$core$Dict$get, wire.c, manualNetworks));
		return A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class('port-wire-card')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('port-wire-head')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('port-wire-title')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$strong,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											A2($author$project$Main$wireDisplayName, wire.d, wire.c))
										])),
									((!$elm$core$String$isEmpty(wire.d)) && (!_Utils_eq(wire.d, wire.c))) ? A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('row-sub mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(wire.c)
										])) : $elm$html$Html$text(''),
									wire.aM ? A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('pill pill-ok')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('online')
										])) : A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('pill pill-info')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('offline')
										]))
								])),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('port-wire-meta mono')
								]),
							_List_fromArray(
								[
									function () {
									var _v0 = wire.bm;
									if (!_v0.$) {
										var b = _v0.a;
										return A2(
											$elm$html$Html$span,
											_List_Nil,
											_List_fromArray(
												[
													$elm$html$Html$text(b)
												]));
									} else {
										return $elm$html$Html$text('');
									}
								}(),
									function () {
									var _v1 = wire.ag;
									if (!_v1.$) {
										var wp = _v1.a;
										return A2(
											$elm$html$Html$span,
											_List_Nil,
											_List_fromArray(
												[
													$elm$html$Html$text('WAN: ' + wp)
												]));
									} else {
										return $elm$html$Html$text('');
									}
								}()
								]))
						])),
					$elm$core$List$isEmpty(ports) ? A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('row-sub')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text('No Ethernet ports discovered yet.')
						])) : A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('port-grid')
						]),
					A2(
						$elm$core$List$map,
						function (p) {
							var selectId = 'port-' + (wire.c + ('-' + p));
							var currentNet = A2(
								$elm$core$Maybe$withDefault,
								'',
								A2($elm$core$Dict$get, p, wire.b9));
							return A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('port-cell')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$label,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('port-label'),
												$elm$html$Html$Attributes$for(selectId)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text(p)
											])),
										A2(
										$elm$html$Html$select,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$id(selectId),
												$elm$html$Html$Attributes$class('port-select'),
												$elm$html$Html$Attributes$value(currentNet),
												$elm$html$Html$Attributes$disabled(isBusy),
												$elm$html$Html$Events$onInput(
												A2($author$project$Main$AssignNetworkPort, wire.c, p))
											]),
										networkOptions(currentNet))
									]));
						},
						ports)),
					$elm$core$List$isEmpty(wire.bH) ? A2(
					$elm$html$Html$form,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('manual-port-form'),
							$elm$html$Html$Events$onSubmit(
							$author$project$Main$SubmitManualPort(wire.c)),
							A2($elm$html$Html$Attributes$attribute, 'autocomplete', 'off')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('manual-port-field')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$label,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('port-label'),
											$elm$html$Html$Attributes$for('manual-port-' + wire.c)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Assign port by name')
										])),
									A2(
									$elm$html$Html$input,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$id('manual-port-' + wire.c),
											$elm$html$Html$Attributes$type_('text'),
											$elm$html$Html$Attributes$class('compact-input'),
											$elm$html$Html$Attributes$placeholder('e.g. lan1'),
											$elm$html$Html$Attributes$value(manualPort),
											$elm$html$Html$Events$onInput(
											$author$project$Main$UpdateManualPortName(wire.c)),
											$elm$html$Html$Attributes$required(true)
										]),
									_List_Nil)
								])),
							A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('manual-port-field')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$label,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('port-label'),
											$elm$html$Html$Attributes$for('manual-net-' + wire.c)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Network')
										])),
									A2(
									$elm$html$Html$select,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$id('manual-net-' + wire.c),
											$elm$html$Html$Attributes$class('port-select'),
											$elm$html$Html$Attributes$value(manualNet),
											$elm$html$Html$Events$onInput(
											$author$project$Main$UpdateManualPortNetwork(wire.c))
										]),
									networkOptions(manualNet))
								])),
							A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('submit'),
									$elm$html$Html$Attributes$class('subtle-btn'),
									$elm$html$Html$Attributes$disabled(isBusy)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('Assign')
								]))
						])) : $elm$html$Html$text('')
				]));
	});
var $author$project$Main$viewWifiTab = function (model) {
	var loadedSnap = function () {
		var _v4 = model.i;
		if (_v4.$ === 2) {
			var s = _v4.a;
			return $elm$core$Maybe$Just(s);
		} else {
			return $elm$core$Maybe$Nothing;
		}
	}();
	var isBusy = model.a > 0;
	return A2(
		$elm$html$Html$div,
		_List_Nil,
		_List_fromArray(
			[
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Wi-Fi networks')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Wi-Fi Networks')
									])),
								A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('head-actions')
									]),
								_List_fromArray(
									[
										A2(
										$elm$html$Html$button,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$type_('button'),
												$elm$html$Html$Attributes$class('text-link'),
												$elm$html$Html$Events$onClick($author$project$Main$RefreshNetworks),
												$elm$html$Html$Attributes$disabled(isBusy)
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('Refresh')
											])),
										_Utils_eq(model.W, $elm$core$Maybe$Nothing) ? A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('quick-add-group')
											]),
										_List_fromArray(
											[
												A2(
												$elm$html$Html$button,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$type_('button'),
														$elm$html$Html$Attributes$class('subtle-btn'),
														$elm$html$Html$Events$onClick(
														$author$project$Main$OpenNewNetworkForm('main')),
														$elm$html$Html$Attributes$disabled(isBusy)
													]),
												_List_fromArray(
													[
														$elm$html$Html$text('+ Add Network')
													])),
												A2(
												$elm$html$Html$button,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$type_('button'),
														$elm$html$Html$Attributes$class('subtle-btn quick-add-iot'),
														$elm$html$Html$Events$onClick(
														$author$project$Main$OpenNewNetworkForm('iot')),
														$elm$html$Html$Attributes$disabled(isBusy)
													]),
												_List_fromArray(
													[
														$elm$html$Html$text('+ Add IoT')
													])),
												A2(
												$elm$html$Html$button,
												_List_fromArray(
													[
														$elm$html$Html$Attributes$type_('button'),
														$elm$html$Html$Attributes$class('subtle-btn quick-add-guest'),
														$elm$html$Html$Events$onClick(
														$author$project$Main$OpenNewNetworkForm('guest')),
														$elm$html$Html$Attributes$disabled(isBusy)
													]),
												_List_fromArray(
													[
														$elm$html$Html$text('+ Add Guest')
													]))
											])) : $elm$html$Html$text('')
									]))
							])),
						function () {
						var _v0 = model.W;
						if (!_v0.$) {
							var form = _v0.a;
							return A3($author$project$Main$viewNetworkForm, model.k, isBusy, form);
						} else {
							return $elm$html$Html$text('');
						}
					}(),
						function () {
						var _v1 = model.i;
						switch (_v1.$) {
							case 0:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading Wi-Fi networks…')
										]));
							case 1:
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading Wi-Fi networks…')
										]));
							case 3:
								var err = _v1.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							default:
								var snap = _v1.a;
								if ($elm$core$List$isEmpty(snap.i)) {
									return A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('empty-line')
											]),
										_List_fromArray(
											[
												$elm$html$Html$text('No Wi-Fi networks configured yet.')
											]));
								} else {
									var isOnlyNetwork = $elm$core$List$length(snap.i) <= 1;
									return A2(
										$elm$html$Html$div,
										_List_fromArray(
											[
												$elm$html$Html$Attributes$class('wifi-card-list')
											]),
										A2(
											$elm$core$List$map,
											A4($author$project$Main$viewNetworkCard, model.k, isBusy, isOnlyNetwork, model.U),
											snap.i));
								}
						}
					}()
					])),
				A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section'),
						A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Ethernet port assignment')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Ethernet Port Assignment')
									]))
							])),
						function () {
						if (loadedSnap.$ === 1) {
							var _v3 = model.i;
							if (_v3.$ === 3) {
								var err = _v3.a;
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(err)
										]));
							} else {
								return A2(
									$elm$html$Html$div,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('empty-line')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Loading Ethernet ports…')
										]));
							}
						} else {
							var snap = loadedSnap.a;
							return $elm$core$List$isEmpty(snap.F) ? A2(
								$elm$html$Html$div,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('empty-line')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('No WIREs enrolled yet.')
									])) : A2(
								$elm$html$Html$div,
								_List_Nil,
								A2(
									$elm$core$List$map,
									A4($author$project$Main$viewWirePortsCard, isBusy, snap.i, model.aD, model.a7),
									snap.F));
						}
					}()
					]))
			]));
};
var $author$project$Main$viewBody = function (model) {
	var _v0 = model.ae;
	switch (_v0.$) {
		case 2:
			var snap = _v0.a;
			var _v1 = snap.r;
			if (_v1.$ === 1) {
				return A2($author$project$Main$viewSetupView, snap, model);
			} else {
				var gen = _v1.a;
				return A2(
					$elm$html$Html$div,
					_List_Nil,
					_List_fromArray(
						[
							$author$project$Main$viewTabBar(model),
							A2(
							$elm$html$Html$main_,
							_List_Nil,
							_List_fromArray(
								[
									function () {
									if ((!model.k) && $author$project$Main$isExpertOnlyTab(model.S)) {
										return A3($author$project$Main$viewOverviewTab, gen, snap, model);
									} else {
										var _v2 = model.S;
										switch (_v2) {
											case 0:
												return A3($author$project$Main$viewOverviewTab, gen, snap, model);
											case 1:
												return $author$project$Main$viewWifiTab(model);
											case 2:
												return $author$project$Main$viewFabricTab(model);
											case 3:
												return $author$project$Main$viewRfTab(model);
											case 4:
												return $author$project$Main$viewUpgradesTab(model);
											case 5:
												return $author$project$Main$viewHealthTab(model);
											default:
												return $author$project$Main$viewClusterTab(model);
										}
									}
								}()
								]))
						]));
			}
		case 3:
			var err = _v0.a;
			return A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('section-head')
							]),
						_List_fromArray(
							[
								A2(
								$elm$html$Html$h2,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$class('section-title')
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Controller Unreachable')
									])),
								A2(
								$elm$html$Html$button,
								_List_fromArray(
									[
										$elm$html$Html$Attributes$type_('button'),
										$elm$html$Html$Attributes$class('text-link'),
										$elm$html$Html$Events$onClick($author$project$Main$RetryStatus)
									]),
								_List_fromArray(
									[
										$elm$html$Html$text('Retry')
									]))
							])),
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('empty-line')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text(err)
							]))
					]));
		default:
			return A2(
				$elm$html$Html$section,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('section')
					]),
				_List_fromArray(
					[
						A2(
						$elm$html$Html$div,
						_List_fromArray(
							[
								$elm$html$Html$Attributes$class('empty-line')
							]),
						_List_fromArray(
							[
								$elm$html$Html$text('Connecting to HEAD controller…')
							]))
					]));
	}
};
var $author$project$Main$DismissFeedback = {$: 1};
var $author$project$Main$viewFeedback = function (maybeFb) {
	if (maybeFb.$ === 1) {
		return $elm$html$Html$text('');
	} else {
		var fb = maybeFb.a;
		var kindClass = function () {
			var _v1 = fb.y;
			switch (_v1) {
				case 0:
					return 'feedback-bar ok';
				case 1:
					return 'feedback-bar err';
				default:
					return 'feedback-bar info';
			}
		}();
		return A2(
			$elm$html$Html$div,
			_List_fromArray(
				[
					$elm$html$Html$Attributes$class(kindClass),
					A2($elm$html$Html$Attributes$attribute, 'role', 'status'),
					A2($elm$html$Html$Attributes$attribute, 'aria-live', 'polite')
				]),
			_List_fromArray(
				[
					A2(
					$elm$html$Html$span,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('feedback-text')
						]),
					_List_fromArray(
						[
							$elm$html$Html$text(fb.a8)
						])),
					A2(
					$elm$html$Html$div,
					_List_fromArray(
						[
							$elm$html$Html$Attributes$class('feedback-actions')
						]),
					_List_fromArray(
						[
							A2(
							$elm$html$Html$button,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$type_('button'),
									$elm$html$Html$Attributes$class('dismiss-btn'),
									A2($elm$html$Html$Attributes$attribute, 'aria-label', 'Dismiss message'),
									$elm$html$Html$Events$onClick($author$project$Main$DismissFeedback)
								]),
							_List_fromArray(
								[
									$elm$html$Html$text('×')
								]))
						]))
				]));
	}
};
var $author$project$Main$OpenAlertsBadge = {$: 4};
var $author$project$Main$ToggleExpertMode = {$: 3};
var $author$project$Main$clusterRoleText = function (state) {
	if (state.$ === 2) {
		var c = state.a;
		return $author$project$Main$normalizeClusterRole(c);
	} else {
		return 'standalone';
	}
};
var $elm$html$Html$h1 = _VirtualDom_node('h1');
var $elm$html$Html$header = _VirtualDom_node('header');
var $author$project$Main$viewHeader = function (model) {
	var pendingCount = $author$project$Main$pendingWireCount(model.m);
	var clusterRoleLabel = $author$project$Main$clusterRoleText(model.x);
	var clusterRoleClass = function () {
		switch (clusterRoleLabel) {
			case 'leader':
				return 'badge badge-btn badge-ok';
			case 'follower':
				return 'badge badge-btn badge-accent';
			default:
				return 'badge badge-btn';
		}
	}();
	return A2(
		$elm$html$Html$header,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('header')
			]),
		_List_fromArray(
			[
				A2(
				$elm$html$Html$h1,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('wordmark')
					]),
				_List_fromArray(
					[
						$elm$html$Html$text('headwires')
					])),
				function () {
				var _v0 = model.ae;
				switch (_v0.$) {
					case 1:
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('header-right')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('header-meta mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('connecting…')
										]))
								]));
					case 0:
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('header-right')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('header-meta mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('connecting…')
										]))
								]));
					case 3:
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('header-right')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('header-meta mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('unreachable')
										])),
									A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('button'),
											$elm$html$Html$Attributes$class('text-link'),
											$elm$html$Html$Events$onClick($author$project$Main$RetryStatus)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text('Retry')
										]))
								]));
					default:
						var snap = _v0.a;
						var genText = function () {
							var _v1 = snap.r;
							if (!_v1.$) {
								var g = _v1.a;
								return 'gen ' + $elm$core$String$fromInt(g);
							} else {
								return 'setup required';
							}
						}();
						var connCount = $elm$core$List$length(snap.a4);
						var connText = (!connCount) ? 'no wire' : ($elm$core$String$fromInt(connCount) + (' wire' + $author$project$Main$plural(connCount)));
						return A2(
							$elm$html$Html$div,
							_List_fromArray(
								[
									$elm$html$Html$Attributes$class('header-right')
								]),
							_List_fromArray(
								[
									A2(
									$elm$html$Html$span,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$class('header-meta mono')
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(connText + (' · ' + genText))
										])),
									((!_Utils_eq(snap.r, $elm$core$Maybe$Nothing)) && (pendingCount > 0)) ? A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('button'),
											$elm$html$Html$Attributes$class('badge badge-btn badge-warn'),
											$elm$html$Html$Events$onClick(
											$author$project$Main$SelectTab(
												model.k ? 2 : 0))
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											$elm$core$String$fromInt(pendingCount) + ' pending')
										])) : $elm$html$Html$text(''),
									((!_Utils_eq(snap.r, $elm$core$Maybe$Nothing)) && (model.R > 0)) ? A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('button'),
											$elm$html$Html$Attributes$class('badge badge-btn badge-err'),
											$elm$html$Html$Events$onClick($author$project$Main$OpenAlertsBadge)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											$elm$core$String$fromInt(model.R) + (' alert' + $author$project$Main$plural(model.R)))
										])) : $elm$html$Html$text(''),
									((!_Utils_eq(snap.r, $elm$core$Maybe$Nothing)) && model.k) ? A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('button'),
											$elm$html$Html$Attributes$class(clusterRoleClass),
											$elm$html$Html$Events$onClick(
											$author$project$Main$SelectTab(6))
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(clusterRoleLabel)
										])) : $elm$html$Html$text(''),
									(!_Utils_eq(snap.r, $elm$core$Maybe$Nothing)) ? A2(
									$elm$html$Html$button,
									_List_fromArray(
										[
											$elm$html$Html$Attributes$type_('button'),
											$elm$html$Html$Attributes$classList(
											_List_fromArray(
												[
													_Utils_Tuple2('expert-toggle', true),
													_Utils_Tuple2('is-active', model.k)
												])),
											A2(
											$elm$html$Html$Attributes$attribute,
											'aria-pressed',
											model.k ? 'true' : 'false'),
											$elm$html$Html$Events$onClick($author$project$Main$ToggleExpertMode)
										]),
									_List_fromArray(
										[
											$elm$html$Html$text(
											model.k ? '[x] Expert' : '[ ] Expert')
										])) : $elm$html$Html$text('')
								]));
				}
			}()
			]));
};
var $author$project$Main$view = function (model) {
	return A2(
		$elm$html$Html$div,
		_List_fromArray(
			[
				$elm$html$Html$Attributes$class('page')
			]),
		_List_fromArray(
			[
				$author$project$Main$viewHeader(model),
				(model.a > 0) ? A2(
				$elm$html$Html$div,
				_List_fromArray(
					[
						$elm$html$Html$Attributes$class('loading-line')
					]),
				_List_Nil) : $elm$html$Html$text(''),
				$author$project$Main$viewFeedback(model.b),
				$author$project$Main$viewBody(model)
			]));
};
var $author$project$Main$main = $elm$browser$Browser$element(
	{d_: $author$project$Main$init, ec: $author$project$Main$subscriptions, ef: $author$project$Main$update, eg: $author$project$Main$view});
_Platform_export({'Main':{'init':$author$project$Main$main(
	$elm$json$Json$Decode$succeed(0))(0)}});}(this));
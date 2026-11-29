---
tags: [python, ffi, java, dotnet]
---
# The JVM and .NET

Java and C# code runs on a virtual machine. The tools below start that runtime inside the Python process and map its classes to Python objects.

## Java with JPype

[JPype](https://jpype.readthedocs.io) starts a JVM through JNI, the Java Native Interface. Java packages then import like Python modules.

```python
import jpype
import jpype.imports  # enables "from java.x import Y"

jpype.startJVM(classpath=["lib/*"])  # jars your code needs

from java.lang import Math
from java.util import ArrayList

print(Math.max(2, 3))  # 3

xs = ArrayList()
xs.add("a")
xs.add("b")
print(xs.size(), list(xs))  # 2 ['a', 'b']

jpype.shutdownJVM()
```

- A process can start the JVM once. After `shutdownJVM` it cannot start again.
- Java exceptions arrive as Python exceptions that you can catch by their Java class.
- [Py4J](https://www.py4j.org) talks to a separate JVM over a socket instead. That trades speed for isolation, as in [[out-of-process]].

## .NET with pythonnet

[pythonnet](https://pythonnet.github.io) loads the .NET runtime and exposes assemblies through the `clr` module.

```python
from pythonnet import load
load("coreclr")  # .NET Core / .NET 5+; the default on Windows is .NET Framework

import clr
from System import Math
from System.Collections.Generic import List

print(Math.Max(2, 3))  # 3

xs = List[int]()
xs.Add(1)
xs.Add(2)
print(xs.Count)  # 2

clr.AddReference("MyLibrary")  # MyLibrary.dll, found on sys.path
from MyLibrary import Calculator
```

- Generic types take their type arguments in square brackets: `List[int]`, `Dictionary[str, int]`.
- pythonnet also works the other way: C# code can embed Python.

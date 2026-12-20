// OCCT geometric helper process for axialCAD (phase 1).
// Separate process, JSON-lines protocol over stdin/stdout.
// Part of the isolated geometric component; OCCT itself is LGPL-2.1 with
// exception (see LICENSE-OCCT.txt). axialCAD-side code: MIT/Apache-2.0.
//
// Protocol: one JSON object per line in, one JSON object per line out.
// Every request has "op" and "id"; every response echoes "id" and either
// carries result fields or "error". The helper never exits on a bad request.

#include <BRepAlgoAPI_Fuse.hxx>
#include <BRepAlgoAPI_Cut.hxx>
#include <BRepAlgoAPI_Common.hxx>
#include <BRepBuilderAPI_Transform.hxx>
#include <BRepBuilderAPI_MakeFace.hxx>
#include <BRepBuilderAPI_MakePolygon.hxx>
#include <BRepCheck_Analyzer.hxx>
#include <BRepGProp.hxx>
#include <BRepMesh_IncrementalMesh.hxx>
#include <BRepPrimAPI_MakeBox.hxx>
#include <BRepPrimAPI_MakeCylinder.hxx>
#include <BRepPrimAPI_MakeSphere.hxx>
#include <BRepPrimAPI_MakePrism.hxx>
#include <BRepTools.hxx>
#include <BRep_Builder.hxx>
#include <BRepBndLib.hxx>
#include <Bnd_Box.hxx>
#include <BRep_Tool.hxx>
#include <GProp_GProps.hxx>
#include <ShapeUpgrade_UnifySameDomain.hxx>
#include <TopExp_Explorer.hxx>
#include <TopAbs.hxx>
#include <TopoDS.hxx>
#include <TopoDS_Shape.hxx>
#include <gp_Ax2.hxx>
#include <gp_Dir.hxx>
#include <gp_Pnt.hxx>
#include <gp_Trsf.hxx>
#include <gp_Vec.hxx>
#include <Poly_Triangulation.hxx>
#include <Standard_Failure.hxx>

#include <cmath>
#include <cstdint>
#include <cstring>
#include <iostream>
#include <sstream>
#include <string>
#include <vector>

// ---------------- minimal JSON (parse + write) ----------------
namespace json {
struct Value {
  enum Type { NUL, BOOL, NUM, STR, ARR, OBJ } type = NUL;
  bool b = false;
  double num = 0;
  std::string str;
  std::vector<Value> arr;
  std::vector<std::pair<std::string, Value>> obj;
  const Value* get(const std::string& k) const {
    for (auto& kv : obj) if (kv.first == k) return &kv.second;
    return nullptr;
  }
  double num_or(double d) const { return type == NUM ? num : d; }
  std::string str_or(const std::string& d) const { return type == STR ? str : d; }
};

struct Parser {
  const char* p;
  const char* end;
  bool ok = true;
  Parser(const std::string& s) : p(s.data()), end(s.data() + s.size()) {}
  void ws() { while (p < end && (*p == ' ' || *p == '\t' || *p == '\n' || *p == '\r')) ++p; }
  bool eat(char c) { ws(); if (p < end && *p == c) { ++p; return true; } ok = false; return false; }
  Value parse() { ws(); Value v = value(); ws(); return v; }
  Value value() {
    ws();
    Value v;
    if (p >= end) { ok = false; return v; }
    char c = *p;
    if (c == '{') {
      ++p; v.type = Value::OBJ; ws();
      if (p < end && *p == '}') { ++p; return v; }
      while (ok) {
        ws();
        Value k = value();
        if (k.type != Value::STR || !eat(':')) { ok = false; return v; }
        Value val = value();
        v.obj.emplace_back(k.str, std::move(val));
        ws();
        if (p < end && *p == ',') { ++p; continue; }
        if (p < end && *p == '}') { ++p; break; }
        ok = false; break;
      }
    } else if (c == '[') {
      ++p; v.type = Value::ARR; ws();
      if (p < end && *p == ']') { ++p; return v; }
      while (ok) {
        v.arr.push_back(value());
        ws();
        if (p < end && *p == ',') { ++p; continue; }
        if (p < end && *p == ']') { ++p; break; }
        ok = false; break;
      }
    } else if (c == '"') {
      ++p; v.type = Value::STR;
      while (p < end && *p != '"') {
        if (*p == '\\' && p + 1 < end) {
          ++p;
          switch (*p) {
            case 'n': v.str += '\n'; break;
            case 't': v.str += '\t'; break;
            case 'r': v.str += '\r'; break;
            case 'u': { // skip \uXXXX (ASCII-only protocol)
              p += 4; v.str += '?'; break;
            }
            default: v.str += *p; break;
          }
          ++p;
        } else {
          v.str += *p;
          ++p;
        }
      }
      if (p < end) ++p; else ok = false;
    } else if (c == 't') { if (end - p >= 4 && std::strncmp(p, "true", 4) == 0) { p += 4; v.type = Value::BOOL; v.b = true; } else ok = false; }
    else if (c == 'f') { if (end - p >= 5 && std::strncmp(p, "false", 5) == 0) { p += 5; v.type = Value::BOOL; } else ok = false; }
    else if (c == 'n') { if (end - p >= 4 && std::strncmp(p, "null", 4) == 0) { p += 4; } else ok = false; }
    else {
      char* e = nullptr;
      v.num = std::strtod(p, &e);
      if (e == p) { ok = false; } else { p = e; v.type = Value::NUM; }
    }
    return v;
  }
};

std::string escape(const std::string& s) {
  std::string o;
  for (char c : s) {
    switch (c) {
      case '"': o += "\\\""; break;
      case '\\': o += "\\\\"; break;
      case '\n': o += "\\n"; break;
      case '\r': o += "\\r"; break;
      case '\t': o += "\\t"; break;
      default: o += c;
    }
  }
  return o;
}

std::string num(double v) {
  if (std::isnan(v)) return "null";
  if (std::isinf(v)) return v > 0 ? "1e999" : "-1e999";
  char buf[32];
  std::snprintf(buf, sizeof buf, "%.17g", v);
  return buf;
}

std::string vec3(double x, double y, double z) {
  return "[" + num(x) + "," + num(y) + "," + num(z) + "]";
}

// base64 (standard alphabet, with padding)
std::string b64encode(const std::string& data) {
  static const char* tbl = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  std::string out;
  size_t i = 0;
  while (i + 3 <= data.size()) {
    uint32_t n = ((uint8_t)data[i] << 16) | ((uint8_t)data[i+1] << 8) | (uint8_t)data[i+2];
    out += tbl[(n >> 18) & 63]; out += tbl[(n >> 12) & 63];
    out += tbl[(n >> 6) & 63]; out += tbl[n & 63];
    i += 3;
  }
  size_t rem = data.size() - i;
  if (rem == 1) {
    uint32_t n = (uint8_t)data[i] << 16;
    out += tbl[(n >> 18) & 63]; out += tbl[(n >> 12) & 63]; out += "==";
  } else if (rem == 2) {
    uint32_t n = ((uint8_t)data[i] << 16) | ((uint8_t)data[i+1] << 8);
    out += tbl[(n >> 18) & 63]; out += tbl[(n >> 12) & 63]; out += tbl[(n >> 6) & 63]; out += "=";
  }
  return out;
}
} // namespace json

// ---------------- shape store ----------------
namespace {
std::vector<TopoDS_Shape> g_shapes;

int store(const TopoDS_Shape& s) {
  if (s.IsNull()) return -1;
  g_shapes.push_back(s);
  return (int)g_shapes.size() - 1;
}

TopoDS_Shape* get(int h) {
  if (h < 0 || h >= (int)g_shapes.size()) return nullptr;
  return &g_shapes[(size_t)h];
}

bool vec3const(const json::Value* v, double& x, double& y, double& z) {
  if (!v || v->type != json::Value::ARR || v->arr.size() != 3) return false;
  if (v->arr[0].type != json::Value::NUM || v->arr[1].type != json::Value::NUM || v->arr[2].type != json::Value::NUM) return false;
  x = v->arr[0].num; y = v->arr[1].num; z = v->arr[2].num;
  return true;
}

int count_type(const TopoDS_Shape& s, TopAbs_ShapeEnum t) {
  int n = 0;
  for (TopExp_Explorer ex(s, t); ex.More(); ex.Next()) ++n;
  return n;
}

// binary STL bytes of a meshed shape (orientation-aware)
std::string stl_bytes(const TopoDS_Shape& s, double deflection, int& tri_count) {
  BRepMesh_IncrementalMesh mesh(s, deflection, Standard_False, 0.2, Standard_True);
  if (!mesh.IsDone()) return "";
  struct Tri { float n[3]; float v[3][3]; };
  std::vector<Tri> tris;
  for (TopExp_Explorer ex(s, TopAbs_FACE); ex.More(); ex.Next()) {
    const TopoDS_Face& f = TopoDS::Face(ex.Current());
    TopLoc_Location loc;
    Handle(Poly_Triangulation) tri = BRep_Tool::Triangulation(f, loc);
    if (tri.IsNull()) continue;
    gp_Trsf tr = loc.Transformation();
    const bool reversed = (f.Orientation() == TopAbs_REVERSED);
    for (int i = 1; i <= tri->NbTriangles(); ++i) {
      const Poly_Triangle& t = tri->Triangle(i);
      int i1, i2, i3; t.Get(i1, i2, i3);
      if (reversed) { int tmp = i2; i2 = i3; i3 = tmp; }
      gp_Pnt p1 = tri->Node(i1).Transformed(tr);
      gp_Pnt p2 = tri->Node(i2).Transformed(tr);
      gp_Pnt p3 = tri->Node(i3).Transformed(tr);
      Tri tr2;
      gp_Vec e1(p1, p2), e2(p1, p3);
      gp_Vec nn = e1.Crossed(e2);
      if (nn.Magnitude() > 0) nn.Normalize();
      tr2.n[0] = (float)nn.X(); tr2.n[1] = (float)nn.Y(); tr2.n[2] = (float)nn.Z();
      tr2.v[0][0] = (float)p1.X(); tr2.v[0][1] = (float)p1.Y(); tr2.v[0][2] = (float)p1.Z();
      tr2.v[1][0] = (float)p2.X(); tr2.v[1][1] = (float)p2.Y(); tr2.v[1][2] = (float)p2.Z();
      tr2.v[2][0] = (float)p3.X(); tr2.v[2][1] = (float)p3.Y(); tr2.v[2][2] = (float)p3.Z();
      tris.push_back(tr2);
    }
  }
  std::string out;
  char header[80] = {0};
  std::strncpy(header, "axialCAD occt-helper STL", 79);
  out.append(header, 80);
  uint32_t n = (uint32_t)tris.size();
  out.append(reinterpret_cast<const char*>(&n), 4);
  uint16_t attr = 0;
  for (const Tri& t : tris) {
    out.append(reinterpret_cast<const char*>(t.n), 12);
    out.append(reinterpret_cast<const char*>(t.v), 36);
    out.append(reinterpret_cast<const char*>(&attr), 2);
  }
  tri_count = (int)tris.size();
  return out;
}

// raw f32le triangle soup: 9 floats per triangle (x,y,z)*3, no normals
std::string mesh_bytes(const TopoDS_Shape& s, double deflection, int& tri_count) {
  BRepMesh_IncrementalMesh mesh(s, deflection, Standard_False, 0.2, Standard_True);
  if (!mesh.IsDone()) return "";
  std::string out;
  int count = 0;
  for (TopExp_Explorer ex(s, TopAbs_FACE); ex.More(); ex.Next()) {
    const TopoDS_Face& f = TopoDS::Face(ex.Current());
    TopLoc_Location loc;
    Handle(Poly_Triangulation) tri = BRep_Tool::Triangulation(f, loc);
    if (tri.IsNull()) continue;
    gp_Trsf tr = loc.Transformation();
    const bool reversed = (f.Orientation() == TopAbs_REVERSED);
    for (int i = 1; i <= tri->NbTriangles(); ++i) {
      const Poly_Triangle& t = tri->Triangle(i);
      int i1, i2, i3; t.Get(i1, i2, i3);
      if (reversed) { int tmp = i2; i2 = i3; i3 = tmp; }
      gp_Pnt ps[3] = {tri->Node(i1).Transformed(tr), tri->Node(i2).Transformed(tr), tri->Node(i3).Transformed(tr)};
      for (int k = 0; k < 3; ++k) {
        float c[3] = {(float)ps[k].X(), (float)ps[k].Y(), (float)ps[k].Z()};
        out.append(reinterpret_cast<const char*>(c), 12);
      }
      ++count;
    }
  }
  tri_count = count;
  return out;
}
} // namespace

// ---------------- request handling ----------------
static std::string handle_request(const json::Value& req) {
  const json::Value* idv = req.get("id");
  std::string id = idv && idv->type == json::Value::NUM ? json::num(idv->num) : "null";
  const json::Value* opv = req.get("op");
  std::string op = opv ? opv->str_or("") : "";
  std::string respond = "{\"id\":" + id;

  auto err = [&](const std::string& m) {
    return respond + ",\"error\":\"" + json::escape(m) + "\"}";
  };
  auto handle_of = [&](const char* key, int& h) -> bool {
    const json::Value* v = req.get(key);
    if (!v || v->type != json::Value::NUM) return false;
    h = (int)v->num;
    return get(h) != nullptr;
  };

  try {
    if (op == "ping") return respond + ",\"pong\":true}";
    if (op == "reset") { g_shapes.clear(); return respond + ",\"ok\":true}"; }
    if (op == "free") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      g_shapes[(size_t)h] = TopoDS_Shape();
      return respond + ",\"ok\":true}";
    }
    if (op == "box") {
      double ox, oy, oz, dx, dy, dz;
      if (!vec3const(req.get("origin"), ox, oy, oz) || !vec3const(req.get("size"), dx, dy, dz))
        return err("box needs origin[3] and size[3]");
      BRepPrimAPI_MakeBox mk(gp_Pnt(ox, oy, oz), dx, dy, dz);
      TopoDS_Shape s = mk.Shape();
      int h = store(s);
      if (h < 0) return err("box null shape");
      return respond + ",\"handle\":" + std::to_string(h) + "}";
    }
    if (op == "cylinder") {
      double cx, cy, cz, ax, ay, az;
      if (!vec3const(req.get("center"), cx, cy, cz) || !vec3const(req.get("axis"), ax, ay, az))
        return err("cylinder needs center[3] and axis[3]");
      const json::Value* r = req.get("radius");
      const json::Value* hh = req.get("height");
      if (!r || r->type != json::Value::NUM || !hh || hh->type != json::Value::NUM)
        return err("cylinder needs radius and height");
      gp_Ax2 axes(gp_Pnt(cx, cy, cz), gp_Dir(ax, ay, az));
      BRepPrimAPI_MakeCylinder mk(axes, r->num, hh->num);
      int h = store(mk.Shape());
      if (h < 0) return err("cylinder null shape");
      return respond + ",\"handle\":" + std::to_string(h) + "}";
    }
    if (op == "sphere") {
      double cx, cy, cz;
      if (!vec3const(req.get("center"), cx, cy, cz)) return err("sphere needs center[3]");
      const json::Value* r = req.get("radius");
      if (!r || r->type != json::Value::NUM) return err("sphere needs radius");
      BRepPrimAPI_MakeSphere mk(gp_Pnt(cx, cy, cz), r->num);
      int h = store(mk.Shape());
      if (h < 0) return err("sphere null shape");
      return respond + ",\"handle\":" + std::to_string(h) + "}";
    }
    if (op == "fuse" || op == "cut" || op == "common") {
      int a, b;
      if (!handle_of("a", a) || !handle_of("b", b)) return err("bad handle");
      TopoDS_Shape result;
      bool done = false;
      if (op == "fuse") { BRepAlgoAPI_Fuse bo(*get(a), *get(b)); done = bo.IsDone(); if (done) result = bo.Shape(); }
      else if (op == "cut") { BRepAlgoAPI_Cut bo(*get(a), *get(b)); done = bo.IsDone(); if (done) result = bo.Shape(); }
      else { BRepAlgoAPI_Common bo(*get(a), *get(b)); done = bo.IsDone(); if (done) result = bo.Shape(); }
      if (!done) return err("boolean not done");
      int h = store(result);
      if (h < 0) return err("boolean null result");
      return respond + ",\"handle\":" + std::to_string(h) + "}";
    }
    if (op == "volume" || op == "area") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      GProp_GProps props;
      if (op == "volume") BRepGProp::VolumeProperties(*get(h), props);
      else BRepGProp::SurfaceProperties(*get(h), props);
      return respond + ",\"value\":" + json::num(props.Mass()) + "}";
    }
    if (op == "bounds") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      Bnd_Box box;
      BRepBndLib::Add(*get(h), box);
      if (box.IsVoid()) return err("empty bounds");
      Standard_Real x0, y0, z0, x1, y1, z1;
      box.Get(x0, y0, z0, x1, y1, z1);
      return respond + ",\"min\":" + json::vec3(x0, y0, z0) + ",\"max\":" + json::vec3(x1, y1, z1) + "}";
    }
    if (op == "valid") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      BRepCheck_Analyzer ana(*get(h));
      return respond + ",\"valid\":" + (ana.IsValid() ? "true}" : "false}");
    }
    if (op == "counts") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      const TopoDS_Shape& s = *get(h);
      return respond + ",\"faces\":" + std::to_string(count_type(s, TopAbs_FACE)) +
             ",\"shells\":" + std::to_string(count_type(s, TopAbs_SHELL)) +
             ",\"solids\":" + std::to_string(count_type(s, TopAbs_SOLID)) + "}";
    }
    if (op == "unify") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      ShapeUpgrade_UnifySameDomain uni(*get(h), Standard_True, Standard_True, Standard_False);
      uni.Build();
      int nh = store(uni.Shape());
      if (nh < 0) return err("unify null result");
      return respond + ",\"handle\":" + std::to_string(nh) + "}";
    }
    if (op == "transform") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      const json::Value* kind = req.get("kind");
      std::string k = kind ? kind->str_or("") : "";
      gp_Trsf tr;
      if (k == "translate") {
        double dx, dy, dz;
        if (!vec3const(req.get("delta"), dx, dy, dz)) return err("translate needs delta[3]");
        tr.SetTranslation(gp_Vec(dx, dy, dz));
      } else if (k == "rotate") {
        double ox, oy, oz, ax, ay, az;
        if (!vec3const(req.get("origin"), ox, oy, oz) || !vec3const(req.get("axis"), ax, ay, az))
          return err("rotate needs origin[3] and axis[3]");
        const json::Value* ang = req.get("angle_deg");
        if (!ang || ang->type != json::Value::NUM) return err("rotate needs angle_deg");
        tr.SetRotation(gp_Ax1(gp_Pnt(ox, oy, oz), gp_Dir(ax, ay, az)), ang->num * M_PI / 180.0);
      } else if (k == "scale") {
        double ox, oy, oz;
        if (!vec3const(req.get("origin"), ox, oy, oz)) return err("scale needs origin[3]");
        const json::Value* f = req.get("factor");
        if (!f || f->type != json::Value::NUM || f->num <= 0) return err("scale needs positive factor");
        tr.SetScale(gp_Pnt(ox, oy, oz), f->num);
      } else if (k == "mirror") {
        double ox, oy, oz, nx, ny, nz;
        if (!vec3const(req.get("origin"), ox, oy, oz) || !vec3const(req.get("normal"), nx, ny, nz))
          return err("mirror needs origin[3] and normal[3]");
        tr.SetMirror(gp_Ax2(gp_Pnt(ox, oy, oz), gp_Dir(nx, ny, nz)));
      } else {
        return err("unknown transform kind");
      }
      BRepBuilderAPI_Transform mk(*get(h), tr, Standard_True);
      int nh = store(mk.Shape());
      if (nh < 0) return err("transform null result");
      return respond + ",\"handle\":" + std::to_string(nh) + "}";
    }
    if (op == "extrude") {
      // profile: [[x,y],...] closed polygon in plane z = base_z; direction [dx,dy,dz]
      const json::Value* prof = req.get("profile");
      double bz = 0;
      const json::Value* bzv = req.get("base_z");
      if (bzv && bzv->type == json::Value::NUM) bz = bzv->num;
      double dx, dy, dz;
      if (!vec3const(req.get("direction"), dx, dy, dz)) return err("extrude needs direction[3]");
      if (!prof || prof->type != json::Value::ARR || prof->arr.size() < 3) return err("extrude needs profile[[x,y],...]");
      BRepBuilderAPI_MakePolygon poly;
      for (auto& pt : prof->arr) {
        if (pt.type != json::Value::ARR || pt.arr.size() != 2 ||
            pt.arr[0].type != json::Value::NUM || pt.arr[1].type != json::Value::NUM)
          return err("bad profile point");
        poly.Add(gp_Pnt(pt.arr[0].num, pt.arr[1].num, bz));
      }
      poly.Close();
      if (!poly.IsDone()) return err("polygon not done");
      BRepBuilderAPI_MakeFace face(poly.Wire());
      if (!face.IsDone()) return err("face not done (profile must be planar and closed)");
      BRepPrimAPI_MakePrism prism(face.Face(), gp_Vec(dx, dy, dz));
      int h = store(prism.Shape());
      if (h < 0) return err("extrude null result");
      return respond + ",\"handle\":" + std::to_string(h) + "}";
    }
    if (op == "mesh") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      double defl = 0.1;
      const json::Value* d = req.get("deflection");
      if (d && d->type == json::Value::NUM && d->num > 0) defl = d->num;
      int n = 0;
      std::string bytes = mesh_bytes(*get(h), defl, n);
      if (bytes.empty() && n == 0) return err("mesh failed");
      return respond + ",\"count\":" + std::to_string(n) + ",\"base64\":\"" + json::b64encode(bytes) + "\"}";
    }
    if (op == "stl") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      double defl = 0.1;
      const json::Value* d = req.get("deflection");
      if (d && d->type == json::Value::NUM && d->num > 0) defl = d->num;
      int n = 0;
      std::string bytes = stl_bytes(*get(h), defl, n);
      if (bytes.empty()) return err("stl failed");
      return respond + ",\"count\":" + std::to_string(n) + ",\"base64\":\"" + json::b64encode(bytes) + "\"}";
    }
    if (op == "brep") {
      int h;
      if (!handle_of("handle", h)) return err("bad handle");
      std::ostringstream oss;
      BRepTools::Write(*get(h), oss);
      return respond + ",\"base64\":\"" + json::b64encode(oss.str()) + "\"}";
    }
    if (op == "brep_load") {
      const json::Value* b = req.get("base64");
      if (!b || b->type != json::Value::STR) return err("brep_load needs base64");
      // decode base64
      static const std::string tbl = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
      std::string in = b->str, out;
      int val = 0, bits = -8;
      for (char c : in) {
        if (c == '=') break;
        size_t pos = tbl.find(c);
        if (pos == std::string::npos) continue;
        val = (val << 6) | (int)pos;
        bits += 6;
        if (bits >= 0) {
          out += (char)((val >> bits) & 0xFF);
          bits -= 8;
        }
      }
      std::istringstream iss(out);
      TopoDS_Shape s;
      BRep_Builder builder;
      BRepTools::Read(s, iss, builder);
      int h = store(s);
      if (h < 0) return err("brep_load null shape");
      return respond + ",\"handle\":" + std::to_string(h) + "}";
    }
    return err("unknown op: " + op);
  } catch (Standard_Failure& f) {
    return err(f.GetMessageString() ? f.GetMessageString() : "Standard_Failure");
  } catch (const std::exception& e) {
    return err(e.what());
  }
}

int main() {
  std::ios::sync_with_stdio(false);
  std::string line;
  while (std::getline(std::cin, line)) {
    if (line.empty()) continue;
    json::Parser parser(line);
    json::Value req = parser.parse();
    std::string response;
    if (!parser.ok || req.type != json::Value::OBJ) {
      response = "{\"id\":null,\"error\":\"malformed request\"}";
    } else {
      response = handle_request(req);
    }
    std::cout << response << "\n" << std::flush;
  }
  return 0;
}

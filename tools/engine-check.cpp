// Engine DJ libraries, checked with libdjinterop (the library Mixxx makes Engine DJ sticks with).
// Not part of dubplate: a check for whoever changes src/enginestick.rs.
//
//   engine-check names              the schemas it knows
//   engine-check create DIR VERSION  a reference library: one song, two playlists (the same one
//                                    `cargo test write_libdjinterop_reference -- --ignored` writes)
//   engine-check dump DIR           load DIR (an "Engine Library" folder), verify its schema and
//                                   print every track and playlist as libdjinterop reads them
//
// Build against a libdjinterop install (Mixxx's build makes one):
//   g++ -std=c++20 -O1 -I$DJI/include tools/engine-check.cpp $DJI/lib/libdjinterop.a -lsqlite3 -lz -o engine-check
// then compare the two with tools/engine-compare.py (see DEVELOPMENT.md).
#include <djinterop/djinterop.hpp>
#include <djinterop/engine/engine.hpp>
#include <iostream>
#include <map>
namespace e = djinterop::engine;
static std::map<std::string, e::engine_schema> S = {
  {"2.18.0", e::engine_schema::schema_2_18_0}, {"2.20.1", e::engine_schema::schema_2_20_1},
  {"2.20.2", e::engine_schema::schema_2_20_2}, {"2.20.3", e::engine_schema::schema_2_20_3},
  {"2.21.0", e::engine_schema::schema_2_21_0}, {"2.21.1", e::engine_schema::schema_2_21_1},
  {"2.21.2", e::engine_schema::schema_2_21_2}, {"3.0.0", e::engine_schema::schema_3_0_0}};
int main(int argc, char** argv) {
  std::string mode = argv[1], dir = argv[2];
  if (mode == "names") { for (auto& [k, v] : S) std::cout << k << " = " << e::to_string(v) << " / " << e::supported_schemas.size() << "\n"; return 0; }
  if (mode == "create") {
    auto db = e::create_database(dir, S.at(argv[3]));
    djinterop::track_snapshot t;
    t.relative_path = "../Contents/Artist/Album/song.mp3";
    t.title = "Song"; t.artist = "Artist"; t.album = "Album"; t.genre = "Techno"; t.comment = "nice";
    t.key = djinterop::musical_key::a_minor; t.bpm = 128.0; t.year = 2020; t.track_number = 3;
    t.bitrate = 320; t.rating = 60; t.file_bytes = 1234567; t.duration = std::chrono::milliseconds{200000};
    t.sample_rate = 44100.0; t.sample_count = 8820000; t.average_loudness = 0; t.main_cue = 22050.0;
    double spb = 44100.0 * 60 / 128;
    t.beatgrid = e::normalize_beatgrid({{0, 22050.0}, {400, 22050.0 + 400 * spb}}, 8820000);
    t.hot_cues.resize(8);
    t.hot_cues[0] = djinterop::hot_cue{"Drop", 441000.0, djinterop::pad_color{255, 0, 0, 255}};
    t.hot_cues[2] = djinterop::hot_cue{"Cue 3", 882000.0, djinterop::pad_color{0, 255, 0, 255}};
    t.loops.resize(8);
    t.loops[1] = djinterop::loop{"Loop 2", 100000.0, 200000.0, djinterop::pad_color{0, 0, 255, 255}};
    for (int i = 0; i < 1024; ++i) t.waveform.push_back({{uint8_t(i % 256), 255}, {uint8_t(i / 4), 255}, {7, 255}});
    auto tr = db.create_track(t);
    auto c = db.create_root_crate("Friday"); c.add_track(tr);
    auto f = db.create_root_crate_after("Sets", c); auto sub = f.create_sub_crate("Saturday"); sub.add_track(tr);
    std::cout << "created " << db.version_name() << " uuid " << db.uuid() << "\n";
    return 0;
  }
  if (mode == "dump") {
    auto db = e::load_database(dir);
    db.verify();
    std::cout << "schema " << db.version_name() << " uuid " << db.uuid() << " verified\n";
    for (auto& t : db.tracks()) std::cout << "track " << t.id() << " " << t.snapshot() << "\n";
    for (auto& c : db.crates()) {
      std::cout << "list " << c.name() << " parent=" << (c.parent() ? c.parent()->name() : "-") << " tracks:";
      for (auto& t : c.tracks()) std::cout << " " << t.id();
      std::cout << "\n";
    }
    std::cout << "root order:"; for (auto& c : db.root_crates()) std::cout << " " << c.name(); std::cout << "\n";
    return 0;
  }
}

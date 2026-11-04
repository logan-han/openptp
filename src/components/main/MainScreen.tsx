import { ActionBar } from "./ActionBar";
import { CatalogContent } from "./CatalogContent";
import { FilterBar } from "./FilterBar";
import { TitleBar } from "./TitleBar";
import "./main.css";

export function MainScreen() {
  return (
    <div className="main-screen" data-testid="main-screen">
      <TitleBar />
      <FilterBar />
      <section className="content" aria-label="Photos on the camera">
        <CatalogContent />
      </section>
      <ActionBar />
    </div>
  );
}
